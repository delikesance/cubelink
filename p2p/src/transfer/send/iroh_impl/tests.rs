use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::types::{Loader, LoaderSpec, Manifest, ManifestFile};
use iroh::protocol::Router;
use iroh::Endpoint;
use iroh_blobs::store::fs::options::Options as FsOptions;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::Hash;
use sha2::{Digest, Sha256};

use super::control::AnswerErr;
use super::{ControlHandler, IrohTransport};
use crate::transfer::send::{AllowList, BlobTransport, FetchRequest, Host, ServeIndex, ServeLimits, CONTROL_ALPN};
use crate::util::lock;

/// Un fichier qui ne correspond plus à l'empreinte annoncée n'est JAMAIS importé ni servi (le manifeste
/// est périmé : l'hôte en est averti) ; une fois réparé, il est servi sous son vrai BLAKE3.
#[tokio::test]
async fn repaired_file_is_not_served_from_stale_cache() {
    let dir = tempfile::tempdir().unwrap();
    let good: Vec<u8> = (0..5000u32).map(|i| (i * 7) as u8).collect();
    let mut evil = good.clone();
    evil[0] ^= 1;
    let path = dir.path().join("mods").join("a.jar");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let sha = hex::encode(Sha256::digest(&good));
    let m = Manifest {
        name: "M".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
        java_major: 21,
        files: vec![ManifestFile {
            path: "mods/a.jar".into(),
            size: good.len() as u64,
            sha256: sha.clone(),
            sha1: None,
            cf_fingerprint: None,
        }],
    };
    let host = Host::new(
        ServeIndex::from_manifest(&m, dir.path()).unwrap(),
        Arc::new(AllowList(vec!["p".into()])),
        ServeLimits::default(),
    );
    let store = FsStore::load(dir.path().join("blobs")).await.unwrap();
    let drifts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let d2 = drifts.clone();
    host.set_on_drift(Arc::new(move || {
        d2.fetch_add(1, Ordering::SeqCst);
    }));
    let ctl = ControlHandler { hosts: Arc::new(move || vec![host.clone()]), store, known: Arc::default() };

    std::fs::write(&path, &evil).unwrap();
    assert!(matches!(ctl.answer("p", &sha).await, Err(AnswerErr::Changed)), "fichier altéré : refusé");
    assert_eq!(drifts.load(Ordering::SeqCst), 1, "l'hôte est averti que son manifeste est périmé");

    // L'hôte répare (même taille ; date de modification forcée différente, la résolution du système de fichiers variant).
    std::fs::write(&path, &good).unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    f.set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
    drop(f);
    let (_, h_good) = ctl.answer("p", &sha).await.unwrap();
    assert_eq!(h_good, Hash::new(&good), "le fichier réparé est servi sous son vrai BLAKE3");
}

/// Plusieurs hôtes servis (partie solo et modpack de groupe) : chaque pair n'obtient que les fichiers d'un hôte
/// qui l'autorise, jamais ceux d'un autre hôte.
#[tokio::test]
async fn each_peer_gets_only_files_of_hosts_that_allow_it() {
    let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (idx1, r1) = one_file(d1.path(), b"mod de la partie solo");
    let (idx2, r2) = one_file(d2.path(), b"mod du modpack du groupe");
    let solo = Host::new(idx1, Arc::new(AllowList(vec!["ami".into()])), ServeLimits::default());
    let group = Host::new(idx2, Arc::new(AllowList(vec!["membre".into()])), ServeLimits::default());
    let store = FsStore::load(d1.path().join("blobs")).await.unwrap();
    let ctl =
        ControlHandler { hosts: Arc::new(move || vec![solo.clone(), group.clone()]), store, known: Arc::default() };
    assert!(ctl.answer("ami", &r1.sha256).await.is_ok());
    assert!(ctl.answer("membre", &r2.sha256).await.is_ok());
    assert!(ctl.answer("ami", &r2.sha256).await.is_err(), "l'ami n'obtient pas le modpack du groupe");
    assert!(ctl.answer("membre", &r1.sha256).await.is_err(), "le membre n'obtient pas la partie solo");
    assert!(matches!(ctl.answer("inconnu", &r1.sha256).await, Err(AnswerErr::Refused)));
}

async fn ep(alpns: bool) -> Endpoint {
    use iroh::endpoint::presets;
    let b = Endpoint::builder(presets::Minimal).relay_mode(iroh::RelayMode::Disabled);
    let b = if alpns { b.alpns(vec![CONTROL_ALPN.to_vec(), iroh_blobs::ALPN.to_vec()]) } else { b };
    b.bind().await.unwrap()
}

fn one_file(dir: &Path, data: &[u8]) -> (ServeIndex, FetchRequest) {
    std::fs::create_dir_all(dir.join("mods")).unwrap();
    std::fs::write(dir.join("mods/a.jar"), data).unwrap();
    let sha = hex::encode(Sha256::digest(data));
    let m = Manifest {
        name: "M".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
        java_major: 21,
        files: vec![ManifestFile {
            path: "mods/a.jar".into(),
            size: data.len() as u64,
            sha256: sha.clone(),
            sha1: None,
            cf_fingerprint: None,
        }],
    };
    let req = FetchRequest { sha256: sha, size: data.len() as u64, dest: dir.join("recu.jar"), resume_from: 0 };
    (ServeIndex::from_manifest(&m, dir).unwrap(), req)
}

/// S5 : le blob reçu est retiré du magasin de l'invité par le ramasse-miettes une fois exporté ; ce que l'hôte
/// sert reste protégé.
#[tokio::test]
async fn received_blob_is_collected_after_export() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 249) as u8).collect();
    let (idx, req) = one_file(dir.path(), &data);
    let (ea, eb) = (ep(true).await, ep(false).await);
    let guest_id = eb.id().to_string();
    let gc = Duration::from_millis(100);
    let a = IrohTransport::with_gc(ea, dir.path().join("a"), gc).await.unwrap();
    let b = IrohTransport::with_gc(eb, dir.path().join("b"), gc).await.unwrap();
    a.serve(Host::new(idx, Arc::new(AllowList(vec![guest_id])), ServeLimits::default())).await.unwrap();
    let peer = b.add_peer(a.addr());
    b.fetch(&peer, &req, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    assert_eq!(std::fs::read(&req.dest).unwrap(), data);
    let hash = Hash::new(&data);
    let mut gone = false;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !b.store.blobs().has(hash).await.unwrap() {
            gone = true;
            break;
        }
    }
    assert!(gone, "le blob reçu reste dans le magasin de l'invité");
    assert!(a.store.blobs().has(hash).await.unwrap(), "le blob servi par l'hôte est protégé");
    a.shutdown().await;
}

/// Hôte courant pilotable (comme `ShareState` côté application) : `set(None)` = partage arrêté.
type Slot = Arc<Mutex<Option<Arc<Host>>>>;

fn serve_dynamic(a: &IrohTransport, slot: &Slot) {
    let slot = slot.clone();
    let (control, blobs) = a.handlers_dynamic(Arc::new(move || lock(&slot).clone()));
    let router =
        Router::builder(a.endpoint.clone()).accept(CONTROL_ALPN, control).accept(iroh_blobs::ALPN, blobs).spawn();
    *lock(&a.router) = Some(router);
}

async fn gone_within(a: &IrohTransport, hash: Hash, secs: u64) -> bool {
    for _ in 0..secs * 10 {
        if !a.store.blobs().has(hash).await.unwrap() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// #90 : la copie d'un fichier servi reste protégée tant que l'hôte le sert (y compris après un recalcul du
/// manifeste qui crée un nouveau `Host`), puis le ramasse-miettes la supprime quand le partage s'arrête, et
/// quand une autre instance partagée ne contient plus le fichier. Vrai disque (`FsStore`), vrai QUIC en boucle locale.
#[tokio::test]
async fn served_copy_is_collected_when_no_longer_shared() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 241) as u8).collect();
    let (idx, req) = one_file(dir.path(), &data);
    let (ea, eb) = (ep(true).await, ep(false).await);
    let guest_id = eb.id().to_string();
    let gc = Duration::from_millis(100);
    let a = IrohTransport::with_gc(ea, dir.path().join("a"), gc).await.unwrap();
    let b = IrohTransport::with_gc(eb, dir.path().join("b"), gc).await.unwrap();
    let allow = Arc::new(AllowList(vec![guest_id]));
    let slot: Slot = Arc::new(Mutex::new(Some(Host::new(idx.clone(), allow.clone(), ServeLimits::default()))));
    serve_dynamic(&a, &slot);
    let peer = b.add_peer(a.addr());
    b.fetch(&peer, &req, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    assert_eq!(std::fs::read(&req.dest).unwrap(), data);
    let hash = Hash::new(&data);
    assert!(a.store.blobs().has(hash).await.unwrap());
    assert_eq!(lock(&a.protected.known).len(), 1);

    // Plusieurs passes du GC avec le même hôte, puis avec un nouvel hôte du même contenu : la copie reste.
    tokio::time::sleep(Duration::from_millis(500)).await;
    *lock(&slot) = Some(Host::new(idx, allow.clone(), ServeLimits::default()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(a.store.blobs().has(hash).await.unwrap(), "copie encore servie : doit rester protégée");
    assert_eq!(lock(&a.protected.known).len(), 1, "nouvel hôte, même contenu : pas de réimport");

    // Autre instance partagée sans ce fichier : la copie est ramassée.
    let other_dir = tempfile::tempdir().unwrap();
    let (other, _) = one_file(other_dir.path(), b"un autre contenu");
    *lock(&slot) = Some(Host::new(other, allow.clone(), ServeLimits::default()));
    assert!(gone_within(&a, hash, 5).await, "la copie d'une autre instance reste dans le magasin");
    assert!(lock(&a.protected.known).is_empty());

    // Re-partage de la première instance : le fichier est de nouveau importé à la demande, puis partage arrêté.
    let (idx, req2) = one_file(dir.path(), &data);
    *lock(&slot) = Some(Host::new(idx, allow, ServeLimits::default()));
    b.fetch(&peer, &req2, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    assert!(a.store.blobs().has(hash).await.unwrap());
    *lock(&slot) = None;
    assert!(gone_within(&a, hash, 5).await, "partage arrêté : la copie reste dans le magasin");
    assert!(lock(&a.protected.known).is_empty());
    a.shutdown().await;
}

/// #90 (migration) : une copie gardée par une étiquette persistante « auto-… » (posée par les versions
/// précédentes) est libérée au démarrage suivant, et ramassée par le ramasse-miettes.
#[tokio::test]
async fn legacy_auto_tags_are_dropped_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("a");
    let data = b"copie heritee d'une ancienne version".to_vec();
    {
        let mut opts = FsOptions::new(&root);
        opts.gc = None;
        let store = FsStore::load_with_opts(root.join("blobs.db"), opts).await.unwrap();
        store.blobs().add_bytes(data.clone()).await.unwrap(); // étiquette persistante automatique
        store.shutdown().await.unwrap();
    }
    let a = IrohTransport::with_gc(ep(true).await, &root, Duration::from_millis(100)).await.unwrap();
    assert!(gone_within(&a, Hash::new(&data), 5).await, "la copie héritée reste dans le magasin");
    a.shutdown().await;
}

/// S8 : un pair qui n'est pas ami est refusé dès la connexion au canal de contrôle.
#[tokio::test]
async fn control_refuses_non_friend_at_connection() {
    let dir = tempfile::tempdir().unwrap();
    let (idx, req) = one_file(dir.path(), b"contenu");
    let (ea, eb) = (ep(true).await, ep(false).await);
    let a = IrohTransport::new(ea, dir.path().join("a")).await.unwrap();
    let b = IrohTransport::new(eb.clone(), dir.path().join("b")).await.unwrap();
    a.serve(Host::new(idx, Arc::new(AllowList(vec!["quelqu-un-d-autre".into()])), ServeLimits::default()))
        .await
        .unwrap();
    let conn = eb.connect(a.addr(), CONTROL_ALPN).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(10), conn.closed()).await.expect("connexion non fermée");
    assert!(format!("{closed:?}").contains("unauthorized"), "{closed:?}");
    let peer = b.add_peer(a.addr());
    assert!(b.fetch(&peer, &req, &|_| {}, &AtomicBool::new(false)).await.is_err());
    a.shutdown().await;
}
