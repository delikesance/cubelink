use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::types::{Error, Loader, LoaderSpec, Manifest, ManifestFile};
use sha2::{Digest, Sha256};

use super::{AllowList, BlobTransport, FetchRequest, Host, MemNetwork, MemTransport, ServeIndex, ServeLimits};

/// SHA-256 hexadécimal (aussi utilisé par les tests de `recv` et `resume`).
pub(crate) fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn manifest(files: Vec<ManifestFile>) -> Manifest {
    Manifest {
        name: "M".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
        java_major: 21,
        files,
    }
}

#[test]
fn index_only_contains_manifest_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mods")).unwrap();
    std::fs::write(dir.path().join("mods/a.jar"), b"aaa").unwrap();
    std::fs::write(dir.path().join("secret.txt"), b"secret").unwrap();
    let m = manifest(vec![ManifestFile {
        path: "mods/a.jar".into(),
        size: 3,
        sha256: sha(b"aaa"),
        sha1: None,
        cf_fingerprint: None,
    }]);
    let idx = ServeIndex::from_manifest(&m, dir.path()).unwrap();
    assert!(idx.get(&sha(b"aaa")).is_some());
    assert!(idx.get(&sha(b"secret")).is_none());
    let bad = manifest(vec![ManifestFile {
        path: "../x".into(),
        size: 1,
        sha256: sha(b"x"),
        sha1: None,
        cf_fingerprint: None,
    }]);
    assert!(ServeIndex::from_manifest(&bad, dir.path()).is_err());
}

#[test]
fn concurrency_and_total_limits() {
    let dir = tempfile::tempdir().unwrap();
    let m = manifest(vec![
        ManifestFile { path: "mods/a.jar".into(), size: 10, sha256: sha(b"a"), sha1: None, cf_fingerprint: None },
        ManifestFile { path: "mods/b.jar".into(), size: 10, sha256: sha(b"b"), sha1: None, cf_fingerprint: None },
    ]);
    let idx = ServeIndex::from_manifest(&m, dir.path()).unwrap();
    let limits = ServeLimits { max_file_bytes: 100, max_total_bytes_per_peer: 15, max_concurrent_per_peer: 1 };
    let host = Host::new(idx, Arc::new(AllowList(vec!["p".into()])), limits);
    let p1 = host.authorize("p", &sha(b"a")).unwrap();
    assert!(matches!(host.authorize("p", &sha(b"b")), Err(Error::Network(_))));
    drop(p1);
    // concurrence libérée, mais le total (10 + 10 > 15) est dépassé
    assert!(matches!(host.authorize("p", &sha(b"b")), Err(Error::Invalid(_))));
    assert!(matches!(host.authorize("intrus", &sha(b"a")), Err(Error::Auth(_))));
    // Une reprise du même fichier ne recompte pas son volume.
    drop(host.authorize("p", &sha(b"a")).unwrap());
    // Nouvelle session (aucun transfert en cours) : le quota repart de zéro.
    host.begin_session("p");
    drop(host.authorize("p", &sha(b"b")).unwrap());
    // Pas de remise à zéro tant qu'un transfert est en cours.
    let held = host.authorize("p", &sha(b"b")).unwrap();
    host.begin_session("p");
    drop(held);
    assert!(matches!(host.authorize("p", &sha(b"a")), Err(Error::Invalid(_))));
}

fn mem_setup(data: &[u8]) -> (tempfile::TempDir, Arc<Host>, Arc<MemNetwork>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mods")).unwrap();
    std::fs::write(dir.path().join("mods/a.jar"), data).unwrap();
    let m = manifest(vec![ManifestFile {
        path: "mods/a.jar".into(),
        size: data.len() as u64,
        sha256: sha(data),
        sha1: None,
        cf_fingerprint: None,
    }]);
    let idx = ServeIndex::from_manifest(&m, dir.path()).unwrap();
    let host = Host::new(idx, Arc::new(AllowList(vec!["guest".into()])), ServeLimits::default());
    (dir, host, MemNetwork::new())
}

fn payload() -> Vec<u8> {
    (0..300_000u32).map(|i| (i % 251) as u8).collect()
}

fn req(data: &[u8], dest: PathBuf, resume_from: u64) -> FetchRequest {
    FetchRequest { sha256: sha(data), size: data.len() as u64, dest, resume_from }
}

#[tokio::test]
async fn mem_resume_transfers_only_the_rest() {
    let data = payload();
    let (dir, host, net) = mem_setup(&data);
    MemTransport::new(net.clone(), "host").serve(host).await.unwrap();
    let guest = MemTransport::new(net, "guest").with_cut_after(100_000);
    let dest = dir.path().join("out.part");
    let cancel = AtomicBool::new(false);
    let err = guest.fetch("host", &req(&data, dest.clone(), 0), &|_| {}, &cancel).await.unwrap_err();
    assert!(matches!(err, Error::Network(_)));
    let have = std::fs::metadata(&dest).unwrap().len();
    assert_eq!(have, 100_000);
    assert_eq!(guest.bytes_transferred(), 100_000);
    guest.fetch("host", &req(&data, dest.clone(), have), &|_| {}, &cancel).await.unwrap();
    assert_eq!(guest.bytes_transferred(), data.len() as u64);
    let got = std::fs::read(&dest).unwrap();
    assert_eq!(sha(&got), sha(&data));
}

#[tokio::test]
async fn mem_inconsistent_offset_restarts_from_zero() {
    let data = payload();
    let (dir, host, net) = mem_setup(&data);
    MemTransport::new(net.clone(), "host").serve(host).await.unwrap();
    let guest = MemTransport::new(net, "guest");
    let dest = dir.path().join("out.part");
    std::fs::write(&dest, b"garbage").unwrap();
    let cancel = AtomicBool::new(false);
    guest.fetch("host", &req(&data, dest.clone(), 1000), &|_| {}, &cancel).await.unwrap();
    assert_eq!(guest.bytes_transferred(), data.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

#[tokio::test]
async fn mem_resume_out_of_bounds_rejected() {
    let data = payload();
    let (dir, host, net) = mem_setup(&data);
    MemTransport::new(net.clone(), "host").serve(host).await.unwrap();
    let guest = MemTransport::new(net, "guest");
    let dest = dir.path().join("out.part");
    let cancel = AtomicBool::new(false);
    let r = req(&data, dest, data.len() as u64 + 1);
    let err = guest.fetch("host", &r, &|_| {}, &cancel).await.unwrap_err();
    assert!(matches!(err, Error::Invalid(_)));
    assert_eq!(guest.bytes_transferred(), 0);
}

#[tokio::test]
async fn mem_resume_does_not_bypass_authorization() {
    let data = payload();
    let (dir, host, net) = mem_setup(&data);
    MemTransport::new(net.clone(), "host").serve(host).await.unwrap();
    let intrus = MemTransport::new(net.clone(), "intrus");
    let cancel = AtomicBool::new(false);
    let dest = dir.path().join("o");
    let err = intrus.fetch("host", &req(&data, dest.clone(), 10), &|_| {}, &cancel).await.unwrap_err();
    assert!(matches!(err, Error::Auth(_)));
    let guest = MemTransport::new(net, "guest");
    let mut r = req(&data, dest, 10);
    r.sha256 = sha(b"inconnu");
    assert!(matches!(guest.fetch("host", &r, &|_| {}, &cancel).await, Err(Error::NotFound(_))));
}
