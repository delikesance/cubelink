use super::*;
use crate::providers::modrinth_api::FileHashes;
use crate::providers::modrinth_api::VersionFile;
use crate::store::index::StoreIndex;
use crate::store::link::LinkKind;
use crate::types::Error;
use sha2::{Digest, Sha256, Sha512};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sha1_of(b: &[u8]) -> String {
    let mut s = Sha1::new();
    s.update(b);
    s.finish()
}

fn file_for(server: &MockServer, content: &[u8]) -> VersionFile {
    VersionFile {
        url: format!("{}/f.jar", server.uri()),
        filename: "f.jar".into(),
        primary: true,
        size: content.len() as u64,
        hashes: FileHashes { sha1: sha1_of(content), sha512: hex::encode(Sha512::digest(content)) },
    }
}

fn opts() -> DlOptions {
    DlOptions { retry_delay: Duration::from_millis(5), ..Default::default() }
}

fn setup() -> (tempfile::TempDir, StoreIndex) {
    let dir = tempfile::tempdir().unwrap();
    let idx = StoreIndex::open(dir.path().join("index.db")).unwrap();
    (dir, idx)
}

/// Nombre d'objets (fichiers nommés par un hash de 64 caractères) dans le magasin.
fn cache_files(root: &Path) -> usize {
    fn walk(p: &Path, n: &mut usize) {
        for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, n);
            } else if p.file_name().is_some_and(|f| f.len() == 64) {
                *n += 1;
            }
        }
    }
    let mut n = 0;
    walk(root, &mut n);
    n
}

#[test]
fn sha1_known_vectors() {
    assert_eq!(sha1_of(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(sha1_of(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    let mut s = Sha1::new();
    for _ in 0..1000 {
        s.update(b"a");
    }
    assert_eq!(s.finish(), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
}

#[tokio::test]
async fn nominal_then_cache_without_request() {
    let server = MockServer::start().await;
    let content = b"contenu du mod".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .expect(1)
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let f = file_for(&server, &content);
    let seen = Arc::new(AtomicU64::new(0));
    let s2 = seen.clone();
    let o = DlOptions { progress: Some(Arc::new(move |d, _| s2.store(d, Ordering::SeqCst))), ..opts() };
    let a = fetch_into_store(&f, dir.path(), &idx, &o).await.unwrap();
    assert!(!a.from_cache);
    assert_eq!(a.size, content.len() as u64);
    assert_eq!(seen.load(Ordering::SeqCst), content.len() as u64);
    assert_eq!(a.sha256, hex::encode(Sha256::digest(&content)));
    assert_eq!(std::fs::read(dir.path().join(&a.rel_path)).unwrap(), content);
    assert!(idx.contains(&a.sha256).unwrap());
    let b = fetch_into_store(&f, dir.path(), &idx, &opts()).await.unwrap();
    assert!(b.from_cache);
    assert_eq!(a.sha256, b.sha256);
}

#[tokio::test]
async fn tampered_file_rejected_and_not_cached() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"altere!".to_vec()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let f = file_for(&server, b"origin!");
    let err = fetch_into_store(&f, dir.path(), &idx, &opts()).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert_eq!(cache_files(dir.path()), 0);
    assert_eq!(idx.total_size().unwrap(), 0);
    assert_eq!(std::fs::read_dir(dir.path().join(".tmp")).unwrap().count(), 0);
}

#[tokio::test]
async fn wrong_size_rejected() {
    let server = MockServer::start().await;
    let content = b"12345678".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let mut f = file_for(&server, &content);
    f.size = 99;
    let err = fetch_into_store(&f, dir.path(), &idx, &opts()).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert_eq!(cache_files(dir.path()), 0);
}

#[tokio::test]
async fn sha1_only_is_verified() {
    let server = MockServer::start().await;
    let content = b"sha1 only".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let mut f = file_for(&server, &content);
    f.hashes.sha512.clear();
    assert!(fetch_into_store(&f, dir.path(), &idx, &opts()).await.is_ok());
    f.hashes.sha1 = "0".repeat(40);
    let (dir2, idx2) = setup();
    assert!(matches!(fetch_into_store(&f, dir2.path(), &idx2, &opts()).await, Err(Error::Integrity { .. })));
}

#[tokio::test]
async fn retry_after_500() {
    let server = MockServer::start().await;
    let content = b"apres 500".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .expect(1)
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let o = fetch_into_store(&file_for(&server, &content), dir.path(), &idx, &opts()).await.unwrap();
    assert!(!o.from_cache);
}

#[tokio::test]
async fn persistent_500_fails_after_three_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(500))
        .expect(3)
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let err = fetch_into_store(&file_for(&server, b"x"), dir.path(), &idx, &opts()).await.unwrap_err();
    assert!(matches!(err, Error::Network(_)));
}

#[tokio::test]
async fn cancellation() {
    let server = MockServer::start().await;
    let content = b"annule".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let f = file_for(&server, &content);
    let o = opts();
    o.cancel.store(true, Ordering::SeqCst);
    assert!(matches!(fetch_into_store(&f, dir.path(), &idx, &o).await, Err(Error::Cancelled)));
    // Annulation déclenchée depuis le callback de progression.
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    let o = DlOptions { cancel, progress: Some(Arc::new(move |_, _| c2.store(true, Ordering::SeqCst))), ..opts() };
    assert!(matches!(fetch_into_store(&f, dir.path(), &idx, &o).await, Err(Error::Cancelled)));
    assert_eq!(cache_files(dir.path()), 0);
}

#[tokio::test]
async fn install_into_instance_and_bad_filenames() {
    let server = MockServer::start().await;
    let content = b"mod installe".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let o = fetch_into_store(&file_for(&server, &content), dir.path(), &idx, &opts()).await.unwrap();
    let game = tempfile::tempdir().unwrap();
    let kind = install_to_instance(&o, dir.path(), &idx, game.path(), "f.jar").unwrap();
    assert!(matches!(kind, LinkKind::HardLink | LinkKind::Copy));
    assert_eq!(std::fs::read(game.path().join("mods/f.jar")).unwrap(), content);
    assert_eq!(idx.get(&o.sha256).unwrap().unwrap().refs, 1);
    for bad in ["../x.jar", "a/b.jar", "a\\b.jar", "..", "", "C:evil.jar", "x\0.jar"] {
        assert!(
            matches!(install_to_instance(&o, dir.path(), &idx, game.path(), bad), Err(Error::Invalid(_))),
            "{bad:?}"
        );
    }
    assert_eq!(idx.get(&o.sha256).unwrap().unwrap().refs, 1);
}

#[tokio::test]
async fn concurrent_same_hash_is_idempotent() {
    let server = MockServer::start().await;
    let content = b"concurrent".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let f = file_for(&server, &content);
    let o = opts();
    let (a, b) = tokio::join!(fetch_into_store(&f, dir.path(), &idx, &o), fetch_into_store(&f, dir.path(), &idx, &o));
    assert_eq!(a.unwrap().sha256, b.unwrap().sha256);
    assert_eq!(cache_files(dir.path()), 1);
}

#[tokio::test]
async fn unverified_download_stores_by_sha256_and_caps_size() {
    let server = MockServer::start().await;
    let content = b"sans hash".to_vec();
    Mock::given(method("GET"))
        .and(path("/f.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.clone()))
        .mount(&server)
        .await;
    let (dir, idx) = setup();
    let url = format!("{}/f.jar", server.uri());
    let o = fetch_into_store_unverified(&url, 1024, dir.path(), &idx, &opts()).await.unwrap();
    assert_eq!(o.sha256, hex::encode(Sha256::digest(&content)));
    assert_eq!(std::fs::read(dir.path().join(&o.rel_path)).unwrap(), content);
    assert!(idx.contains(&o.sha256).unwrap());
    let (dir2, idx2) = setup();
    let err = fetch_into_store_unverified(&url, 3, dir2.path(), &idx2, &opts()).await.unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err:?}");
    assert_eq!(cache_files(dir2.path()), 0);
}

// ---------- flux bloqué (vrai serveur TCP local qui se tait) ----------

/// Serveur local : après la requête, envoie `reply` (peut être vide) puis se tait sans fermer.
async fn mute_server(reply: &'static [u8]) -> String {
    use tokio::io::AsyncReadExt;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((mut sock, _)) = l.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            if !reply.is_empty() {
                let _ = sock.write_all(reply).await;
            }
            held.push(sock);
        }
    });
    format!("http://{addr}/f.jar")
}

const STALLED: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\nabcdef";

fn cancel_after(opts: &DlOptions, ms: u64) {
    let c = opts.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        c.store(true, Ordering::SeqCst);
    });
}

#[tokio::test]
async fn cancel_returns_quickly_on_stalled_stream() {
    let url = mute_server(STALLED).await;
    let (dir, idx) = setup();
    let o = DlOptions { attempts: 1, ..opts() };
    cancel_after(&o, 300);
    let t = std::time::Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(3),
        fetch_into_store_unverified(&url, 10_000_000, dir.path(), &idx, &o),
    )
    .await;
    assert!(matches!(r, Ok(Err(Error::Cancelled))), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(1), "annulation trop lente : {:?}", t.elapsed());
    let parts = std::fs::read_dir(dir.path().join(".tmp")).unwrap().count();
    assert_eq!(parts, 0, ".part non supprimé");
}

#[tokio::test]
async fn cancel_returns_quickly_while_waiting_for_headers() {
    let url = mute_server(b"").await;
    let (dir, idx) = setup();
    let o = DlOptions { attempts: 1, ..opts() };
    cancel_after(&o, 300);
    let t = std::time::Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(3),
        fetch_into_store_unverified(&url, 10_000_000, dir.path(), &idx, &o),
    )
    .await;
    assert!(matches!(r, Ok(Err(Error::Cancelled))), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(1), "annulation trop lente : {:?}", t.elapsed());
}

#[tokio::test]
async fn read_timeout_fails_cleanly_on_stalled_stream() {
    use crate::providers::http::{client_with, Timeouts};
    let url = mute_server(STALLED).await;
    let dir = tempfile::tempdir().unwrap();
    let client = client_with(
        Timeouts { connect: Duration::from_secs(2), read: Duration::from_millis(300), total: None },
        None,
        true,
    );
    let tmp = dir.path().join("x.part");
    let t = std::time::Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(5),
        download_once(&client, &url, 0, &tmp, &DlOptions::default(), None),
    )
    .await;
    match r {
        Ok(Err(Error::Network(m))) => assert!(!m.starts_with("HTTP 4"), "{m}"),
        other => panic!("attendu Network, reçu {other:?}"),
    }
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[test]
fn shared_download_client_has_read_timeout_but_no_total() {
    use crate::providers::http::Timeouts;
    assert!(Timeouts::DOWNLOAD.total.is_none());
    assert!(Timeouts::API.total.is_some());
    assert!(Timeouts::DOWNLOAD.read <= Duration::from_secs(60));
}
