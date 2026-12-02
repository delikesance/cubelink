//! Jeu d'essai commun : fichiers du manifeste, plan et nœuds hôte/invité en mémoire.

use std::sync::Arc;

use core_lib::store::index::StoreIndex;
use core_lib::types::{Loader, LoaderSpec, Manifest, ManifestFile, TransferProgress};

use crate::transfer::plan::Plan;
use crate::transfer::send::tests::sha;
use crate::transfer::send::{AllowList, BlobTransport, Host, MemNetwork, MemTransport, ServeIndex, ServeLimits};

pub(super) struct Fixture {
    pub(super) game: tempfile::TempDir,
    pub(super) store: tempfile::TempDir,
    pub(super) index: StoreIndex,
    pub(super) manifest: Manifest,
    pub(super) plan: Plan,
    pub(super) contents: Vec<Vec<u8>>,
}

pub(super) fn fixture() -> Fixture {
    let game = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(game.path().join("mods")).unwrap();
    let mut files = Vec::new();
    let mut contents = Vec::new();
    for i in 0..5u8 {
        let data: Vec<u8> = (0..(1000 + i as usize * 300)).map(|j| (j as u8).wrapping_mul(i + 3)).collect();
        let path = format!("mods/m{i}.jar");
        std::fs::write(game.path().join(&path), &data).unwrap();
        files.push(ManifestFile {
            path,
            size: data.len() as u64,
            sha256: sha(&data),
            sha1: Some(core_lib::unknown_mods::sha1_hex(&data)),
            cf_fingerprint: None,
        });
        contents.push(data);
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
    Fixture { game, store, index, manifest, plan, contents }
}

pub(super) async fn nodes(fx: &Fixture, allowed: &[&str]) -> (MemTransport, MemTransport) {
    let net = MemNetwork::new();
    let idx = ServeIndex::from_manifest(&fx.manifest, fx.game.path()).unwrap();
    let host =
        Host::new(idx, Arc::new(AllowList(allowed.iter().map(|s| s.to_string()).collect())), ServeLimits::default());
    let a = MemTransport::new(net.clone(), "hote");
    a.serve(host).await.unwrap();
    (a, MemTransport::new(net, "invite"))
}

pub(super) fn quiet(_: TransferProgress) {}
