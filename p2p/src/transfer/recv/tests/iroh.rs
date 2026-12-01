//! Réception sur le vrai transport iroh : hôte hostile et transfert local.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use core_lib::store::index::{object_rel_path, StoreIndex};
use core_lib::types::{Error, Loader, LoaderSpec, Manifest, ManifestFile};

use super::support::{fixture, quiet};
use crate::transfer::recv::{receive_plan, RecvOptions};
use crate::transfer::send::tests::sha;
use crate::transfer::send::{
    AllowList, Host, IrohTransport, ServeIndex, ServeLimits, {BlobTransport, FetchRequest},
};

/// Hôte MALVEILLANT (binaire modifié, sans la garde de l'hôte légitime) : répond au contrôle avec le BLAKE3
/// d'un contenu de même taille mais altéré et le sert via iroh-blobs. L'invité doit le rejeter par sa propre
/// vérification sha256 (`Integrity`), sans rien mettre en cache ni laisser de résidu.
#[derive(Clone)]
struct HostileControl {
    store: iroh_blobs::store::fs::FsStore,
    evil_dir: std::path::PathBuf,
}

impl std::fmt::Debug for HostileControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostileControl")
    }
}

impl iroh::protocol::ProtocolHandler for HostileControl {
    async fn accept(&self, conn: iroh::endpoint::Connection) -> std::result::Result<(), iroh::protocol::AcceptError> {
        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
            let this = self.clone();
            tokio::spawn(async move {
                let mut sha = [0u8; 64];
                if recv.read_exact(&mut sha).await.is_err() {
                    return;
                }
                let sha = String::from_utf8_lossy(&sha).into_owned();
                let tag = this
                    .store
                    .blobs()
                    .add_path_with_opts(iroh_blobs::api::blobs::AddPathOptions {
                        path: this.evil_dir.join(&sha),
                        format: iroh_blobs::BlobFormat::Raw,
                        mode: iroh_blobs::api::blobs::ImportMode::Copy,
                    })
                    .await
                    .unwrap();
                let mut msg = vec![0u8];
                msg.extend_from_slice(tag.hash.as_bytes());
                let _ = send.write_all(&msg).await;
                let _ = send.finish();
                let _ = recv.read_to_end(16).await;
            });
        }
        Ok(())
    }
}

#[tokio::test]
async fn hostile_iroh_host_serving_altered_bytes_is_rejected_by_the_guest() {
    use iroh::endpoint::presets;
    use iroh::protocol::Router;
    use iroh::{Endpoint, RelayMode};

    let fx = fixture();
    let dir = tempfile::tempdir().unwrap();
    // Contenus altérés (même taille), un fichier par sha256 annoncé.
    let evil_dir = dir.path().join("evil");
    std::fs::create_dir_all(&evil_dir).unwrap();
    for (f, data) in fx.manifest.files.iter().zip(&fx.contents) {
        let mut bad = data.clone();
        bad[0] ^= 0xff;
        std::fs::write(evil_dir.join(&f.sha256), &bad).unwrap();
    }
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let ep_b = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let store = iroh_blobs::store::fs::FsStore::load(dir.path().join("host-blobs")).await.unwrap();
    let router = Router::builder(ep_a.clone())
        .accept(crate::transfer::send::CONTROL_ALPN, HostileControl { store: store.clone(), evil_dir })
        .accept(iroh_blobs::ALPN, iroh_blobs::BlobsProtocol::new(&store, None))
        .spawn();
    let b = IrohTransport::new(ep_b, dir.path().join("b")).await.unwrap();
    let peer = b.add_peer(ep_a.addr());
    let cancel = AtomicBool::new(false);
    let opts = RecvOptions { concurrency: 1, ..RecvOptions::default() };
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        receive_plan(&fx.plan, &peer, &b, fx.store.path(), &fx.index, &opts, &quiet, &cancel),
    )
    .await
    .expect("délai dépassé");
    assert!(matches!(r, Err(Error::Integrity { .. })), "{r:?}");
    // Rien dans le cache, rien d'installé, aucun résidu.
    for f in &fx.manifest.files {
        assert!(fx.index.get(&f.sha256).unwrap().is_none());
        assert!(!fx.store.path().join(object_rel_path(&f.sha256).unwrap()).exists());
    }
    assert_eq!(std::fs::read_dir(fx.store.path().join(".tmp")).unwrap().count(), 0);
    let _ = router.shutdown().await;
}

/// S5 : un hôte qui sert un blob plus gros que la taille du manifeste est coupé dès que la taille est dépassée,
/// sans rien écrire dans `dest`.
#[tokio::test]
async fn hostile_iroh_host_sending_more_than_announced_is_cut() {
    use iroh::endpoint::presets;
    use iroh::protocol::Router;
    use iroh::{Endpoint, RelayMode};

    let dir = tempfile::tempdir().unwrap();
    let evil_dir = dir.path().join("evil");
    std::fs::create_dir_all(&evil_dir).unwrap();
    let small = b"petit mod".to_vec();
    let big: Vec<u8> = (0..4_000_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(evil_dir.join(sha(&small)), &big).unwrap();
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let ep_b = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let store = iroh_blobs::store::fs::FsStore::load(dir.path().join("host-blobs")).await.unwrap();
    let router = Router::builder(ep_a.clone())
        .accept(crate::transfer::send::CONTROL_ALPN, HostileControl { store: store.clone(), evil_dir })
        .accept(iroh_blobs::ALPN, iroh_blobs::BlobsProtocol::new(&store, None))
        .spawn();
    let b = IrohTransport::new(ep_b, dir.path().join("b")).await.unwrap();
    let peer = b.add_peer(ep_a.addr());
    let dest = dir.path().join("dest.jar");
    let req = FetchRequest { sha256: sha(&small), size: small.len() as u64, dest: dest.clone(), resume_from: 0 };
    let seen = std::sync::atomic::AtomicU64::new(0);
    let on = |n: u64| {
        seen.fetch_add(n, Ordering::Relaxed);
    };
    let r =
        tokio::time::timeout(std::time::Duration::from_secs(60), b.fetch(&peer, &req, &on, &AtomicBool::new(false)))
            .await
            .expect("délai dépassé");
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(seen.load(Ordering::Relaxed) <= small.len() as u64);
    assert!(!dest.exists(), "rien n'est exporté");
    let _ = router.shutdown().await;
}

/// Pack de `n` mods de `size` octets servi par un vrai hôte iroh local ; renvoie (durée, invité).
async fn iroh_pack(n: usize, size: usize) -> (std::time::Duration, IrohTransport, tempfile::TempDir) {
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode};

    let game = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(game.path().join("mods")).unwrap();
    let mut files = Vec::new();
    for i in 0..n {
        let data: Vec<u8> = (0..size).map(|j| (j as u32).wrapping_mul(i as u32 + 7) as u8).collect();
        let path = format!("mods/m{i}.jar");
        std::fs::write(game.path().join(&path), &data).unwrap();
        files.push(ManifestFile {
            path,
            size: data.len() as u64,
            sha256: sha(&data),
            sha1: None,
            cf_fingerprint: None,
        });
    }
    let manifest = Manifest {
        name: "M".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
        java_major: 21,
        files,
    };
    let index = StoreIndex::open(store.path().join("index.db")).unwrap();
    let plan = crate::transfer::plan::compute_plan(&manifest, &crate::transfer::plan::StoreCache(&index)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ep_a = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .alpns(vec![crate::transfer::send::CONTROL_ALPN.to_vec(), iroh_blobs::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let ep_b = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let guest_id = ep_b.id().to_string();
    let a = IrohTransport::new(ep_a, dir.path().join("a")).await.unwrap();
    let b = IrohTransport::new(ep_b, dir.path().join("b")).await.unwrap();
    let idx = ServeIndex::from_manifest(&manifest, game.path()).unwrap();
    a.serve(Host::new(idx, Arc::new(AllowList(vec![guest_id])), ServeLimits::default())).await.unwrap();
    let peer = b.add_peer(a.addr());
    let cancel = AtomicBool::new(false);
    let t0 = std::time::Instant::now();
    let s = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        receive_plan(&plan, &peer, &b, store.path(), &index, &RecvOptions::default(), &quiet, &cancel),
    )
    .await
    .expect("délai dépassé")
    .unwrap();
    let took = t0.elapsed();
    assert_eq!(s.files as usize, n);
    a.shutdown().await;
    drop((game, store));
    (took, b, dir)
}

/// Mesure : `cargo test -p cubelink-p2p --lib iroh_pack_bench -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "mesure de débit (vrais sockets UDP locaux) ; lancer avec --ignored --nocapture"]
async fn iroh_pack_bench() {
    for (n, size) in [(200usize, 30_000usize), (8, 8_000_000)] {
        let (took, _b, _d) = iroh_pack(n, size).await;
        let mb = (n * size) as f64 / 1e6;
        println!(
            "BENCH {n} fichiers x {size} o : {:.0} ms, {:.1} Mo/s",
            took.as_secs_f64() * 1e3,
            mb / took.as_secs_f64()
        );
    }
}

/// Un pack de nombreux mods ne coûte qu'une connexion de contrôle et une connexion blobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn iroh_many_files_reuse_two_connections() {
    let (_took, b, _d) = iroh_pack(40, 5_000).await;
    assert_eq!(b.connections_opened(), 2);
}

/// Intégration iroh locale : deux endpoints, relais désactivé, adresses IP locales (comme le spike N1).
#[tokio::test]
#[ignore = "ouvre de vrais sockets UDP locaux ; lancer avec --ignored"]
async fn iroh_local_transfer() {
    use iroh::endpoint::presets;
    use iroh::{Endpoint, RelayMode};

    let fx = fixture();
    let dir = tempfile::tempdir().unwrap();
    let ep_a = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .alpns(vec![crate::transfer::send::CONTROL_ALPN.to_vec(), iroh_blobs::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let ep_b = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let guest_id = ep_b.id().to_string();
    let a = IrohTransport::new(ep_a, dir.path().join("a")).await.unwrap();
    let b = IrohTransport::new(ep_b, dir.path().join("b")).await.unwrap();
    let idx = ServeIndex::from_manifest(&fx.manifest, fx.game.path()).unwrap();
    a.serve(Host::new(idx, Arc::new(AllowList(vec![guest_id])), ServeLimits::default())).await.unwrap();
    let peer = b.add_peer(a.addr());
    let cancel = AtomicBool::new(false);
    let s = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        receive_plan(&fx.plan, &peer, &b, fx.store.path(), &fx.index, &RecvOptions::default(), &quiet, &cancel),
    )
    .await
    .expect("délai dépassé")
    .unwrap();
    assert_eq!(s.files, 5);
    a.shutdown().await;
}
