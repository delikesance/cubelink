//! Réception sur transport en mémoire : cas nominal, fichiers altérés et refus.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use core_lib::store::index::object_rel_path;
use core_lib::types::{Error, ManifestFile, TransferPhase, TransferProgress};

use super::support::{fixture, nodes, quiet};
use crate::transfer::plan::Plan;
use crate::transfer::recv::{receive_plan, RecvOptions};
use crate::transfer::send::tests::sha;

#[tokio::test]
async fn nominal_five_files() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    let events = Mutex::new(Vec::new());
    let cb = |p: TransferProgress| events.lock().unwrap().push(p);
    let cancel = AtomicBool::new(false);
    let s = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &RecvOptions::default(), &cb, &cancel)
        .await
        .unwrap();
    assert_eq!(s.files, 5);
    assert_eq!(s.bytes, fx.plan.to_receive_bytes);
    for (f, data) in fx.manifest.files.iter().zip(&fx.contents) {
        let e = fx.index.get(&f.sha256).unwrap().unwrap();
        assert_eq!(std::fs::read(fx.store.path().join(&e.rel_path)).unwrap(), *data);
    }
    let ev = events.lock().unwrap();
    let last = ev.last().unwrap();
    assert_eq!((last.phase, last.files_done, last.files_total), (TransferPhase::Done, 5, 5));
    assert_eq!(last.bytes_done, fx.plan.to_receive_bytes);
    // plus rien à recevoir
    let again =
        crate::transfer::plan::compute_plan(&fx.manifest, &crate::transfer::plan::StoreCache(&fx.index)).unwrap();
    assert_eq!(again.to_receive_count, 0);
}

#[tokio::test]
async fn tampered_file_rejected_and_not_cached() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    // l'hôte altère un fichier (même taille) après la construction du manifeste
    let mut bad = fx.contents[2].clone();
    bad[0] ^= 0xff;
    std::fs::write(fx.game.path().join("mods/m2.jar"), &bad).unwrap();
    let cancel = AtomicBool::new(false);
    let opts = RecvOptions { concurrency: 1, ..RecvOptions::default() };
    let r = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &opts, &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::Integrity { .. })), "{r:?}");
    let sha_bad = &fx.manifest.files[2].sha256;
    assert!(fx.index.get(sha_bad).unwrap().is_none());
    assert!(!fx.store.path().join(object_rel_path(sha_bad).unwrap()).exists());
    // aucun résidu temporaire
    let left = std::fs::read_dir(fx.store.path().join(".tmp")).unwrap().count();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn wrong_claimed_sha1_rejected_and_not_cached() {
    let mut fx = fixture();
    // sha256 et taille corrects, mais sha1 annoncé mensonger
    fx.plan.to_receive[3].sha1 = Some("0".repeat(40));
    let (_a, b) = nodes(&fx, &["invite"]).await;
    let cancel = AtomicBool::new(false);
    let opts = RecvOptions { concurrency: 1, ..RecvOptions::default() };
    let r = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &opts, &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::Integrity { .. })), "{r:?}");
    let sha_bad = &fx.manifest.files[3].sha256;
    assert!(fx.index.get(sha_bad).unwrap().is_none());
    assert!(!fx.store.path().join(object_rel_path(sha_bad).unwrap()).exists());
    assert_eq!(std::fs::read_dir(fx.store.path().join(".tmp")).unwrap().count(), 0);
}

#[tokio::test]
async fn wrong_size_rejected() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    std::fs::write(fx.game.path().join("mods/m1.jar"), b"court").unwrap();
    let cancel = AtomicBool::new(false);
    let r =
        receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &RecvOptions::default(), &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::Integrity { .. })), "{r:?}");
    assert!(fx.index.get(&fx.manifest.files[1].sha256).unwrap().is_none());
}

#[tokio::test]
async fn unauthorized_peer_refused() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["quelquun-d-autre"]).await;
    let cancel = AtomicBool::new(false);
    let r =
        receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &RecvOptions::default(), &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::Auth(_))), "{r:?}");
    assert_eq!(fx.index.total_size().unwrap(), 0);
}

#[tokio::test]
async fn hash_outside_manifest_refused() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    let evil = b"pas dans le manifeste";
    let plan = Plan {
        to_receive: vec![ManifestFile {
            path: "mods/x.jar".into(),
            size: evil.len() as u64,
            sha256: sha(evil),
            sha1: None,
            cf_fingerprint: None,
        }],
        ..Plan::default()
    };
    let cancel = AtomicBool::new(false);
    let r = receive_plan(&plan, "hote", &b, fx.store.path(), &fx.index, &RecvOptions::default(), &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::NotFound(_))), "{r:?}");
}

#[tokio::test]
async fn cancellation_stops_transfer() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    let cancel = AtomicBool::new(true);
    let events = Mutex::new(Vec::new());
    let cb = |p: TransferProgress| events.lock().unwrap().push(p);
    let r = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &RecvOptions::default(), &cb, &cancel).await;
    assert!(matches!(r, Err(Error::Cancelled)));
    assert_eq!(fx.index.total_size().unwrap(), 0);
    assert_eq!(events.lock().unwrap().last().unwrap().phase, TransferPhase::Paused);
}

#[tokio::test]
async fn size_limits_enforced() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    let cancel = AtomicBool::new(false);
    let per_file = RecvOptions { max_file_bytes: 1100, ..RecvOptions::default() };
    let r = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &per_file, &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::Invalid(_))));
    let total = RecvOptions { max_total_bytes: 1000, ..RecvOptions::default() };
    let r = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &total, &quiet, &cancel).await;
    assert!(matches!(r, Err(Error::Invalid(_))));
    assert_eq!(fx.index.total_size().unwrap(), 0);
}

#[tokio::test]
async fn skip_set_is_honoured() {
    let fx = fixture();
    let (_a, b) = nodes(&fx, &["invite"]).await;
    let cancel = AtomicBool::new(false);
    let skip: HashSet<String> = fx.manifest.files.iter().take(2).map(|f| f.sha256.clone()).collect();
    let opts = RecvOptions { skip_sha256: skip, ..RecvOptions::default() };
    let s = receive_plan(&fx.plan, "hote", &b, fx.store.path(), &fx.index, &opts, &quiet, &cancel).await.unwrap();
    assert_eq!(s.files, 3);
}
