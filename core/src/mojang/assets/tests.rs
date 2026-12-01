use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn obj(content: &[u8]) -> (String, AssetObject) {
    let hash = sha1_hex(content);
    (hash.clone(), AssetObject { hash, size: content.len() as u64 })
}

fn opts() -> DownloadOptions {
    DownloadOptions {
        concurrency: 4,
        attempts: 3,
        retry_delay: Duration::from_millis(5),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn index_of(contents: &[Vec<u8>]) -> AssetIndex {
    let objects = contents.iter().enumerate().map(|(i, c)| (format!("f{i}"), obj(c).1)).collect();
    AssetIndex { objects, map_to_resources: false, virtual_: false }
}

async fn serve(server: &MockServer, content: &[u8]) {
    let (h, _) = obj(content);
    Mock::given(method("GET"))
        .and(path(format!("/{}/{}", &h[..2], h)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.to_vec()))
        .mount(server)
        .await;
}

fn dest(dir: &Path, hash: &str) -> PathBuf {
    dir.join("objects").join(&hash[..2]).join(hash)
}

fn part_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn contents(n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|i| format!("asset-{i}").into_bytes()).collect()
}

#[tokio::test]
async fn nominal_20_objects() {
    let server = MockServer::start().await;
    let cs = contents(20);
    for c in &cs {
        serve(&server, c).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let calls = std::sync::Mutex::new(Vec::new());
    download_assets(&index_of(&cs), dir.path(), Some(&server.uri()), |p| calls.lock().unwrap().push(p), 8)
        .await
        .unwrap();
    for c in &cs {
        assert_eq!(std::fs::read(dest(dir.path(), &sha1_hex(c))).unwrap(), *c);
    }
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 20);
    let last = calls.last().unwrap();
    assert_eq!((last.files_done, last.files_total), (20, 20));
    assert_eq!(last.bytes_done, last.bytes_total);
}

#[tokio::test]
async fn existing_valid_object_is_skipped() {
    let server = MockServer::start().await; // aucun mock : toute requête = 404
    let cs = contents(1);
    let dir = tempfile::tempdir().unwrap();
    let d = dest(dir.path(), &sha1_hex(&cs[0]));
    std::fs::create_dir_all(d.parent().unwrap()).unwrap();
    std::fs::write(&d, &cs[0]).unwrap();
    download_assets_with(&index_of(&cs), dir.path(), Some(&server.uri()), |_| {}, &opts()).await.unwrap();
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn corrupted_object_is_redownloaded() {
    let server = MockServer::start().await;
    let cs = contents(1);
    serve(&server, &cs[0]).await;
    let dir = tempfile::tempdir().unwrap();
    let d = dest(dir.path(), &sha1_hex(&cs[0]));
    std::fs::create_dir_all(d.parent().unwrap()).unwrap();
    std::fs::write(&d, b"corrompu").unwrap();
    download_assets_with(&index_of(&cs), dir.path(), Some(&server.uri()), |_| {}, &opts()).await.unwrap();
    assert_eq!(std::fs::read(&d).unwrap(), cs[0]);
}

#[tokio::test]
async fn wrong_sha1_is_rejected_and_not_kept() {
    let server = MockServer::start().await;
    let good = b"attendu".to_vec();
    let (h, _) = obj(&good);
    Mock::given(method("GET"))
        .and(path(format!("/{}/{}", &h[..2], h)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"autre chose".to_vec()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let err =
        download_assets_with(&index_of(&[good]), dir.path(), Some(&server.uri()), |_| {}, &opts()).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert!(!dest(dir.path(), &h).exists());
    assert!(!part_of(&dest(dir.path(), &h)).exists());
}

#[tokio::test]
async fn transient_500_is_retried() {
    let server = MockServer::start().await;
    let c = b"retry".to_vec();
    let (h, _) = obj(&c);
    let p = format!("/{}/{}", &h[..2], h);
    Mock::given(method("GET"))
        .and(path(p.clone()))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(c.clone()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    download_assets_with(&index_of(std::slice::from_ref(&c)), dir.path(), Some(&server.uri()), |_| {}, &opts())
        .await
        .unwrap();
    assert_eq!(std::fs::read(dest(dir.path(), &h)).unwrap(), c);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn persistent_500_fails_after_three_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let err = download_assets_with(&index_of(&contents(1)), dir.path(), Some(&server.uri()), |_| {}, &opts())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Network(_)));
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
}

#[tokio::test]
async fn cancellation_returns_cancelled() {
    let server = MockServer::start().await;
    let cs = contents(5);
    for c in &cs {
        serve(&server, c).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let o = opts();
    o.cancel.store(true, Ordering::SeqCst);
    let err = download_assets_with(&index_of(&cs), dir.path(), Some(&server.uri()), |_| {}, &o).await.unwrap_err();
    assert!(matches!(err, Error::Cancelled));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_during_download() {
    let server = MockServer::start().await;
    let cs = contents(10);
    for c in &cs {
        serve(&server, c).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts();
    o.concurrency = 1;
    let cancel = o.cancel.clone();
    let err = download_assets_with(
        &index_of(&cs),
        dir.path(),
        Some(&server.uri()),
        move |_| cancel.store(true, Ordering::SeqCst),
        &o,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled));
}

#[tokio::test]
async fn leftover_part_file_is_overwritten() {
    let server = MockServer::start().await;
    let cs = contents(1);
    serve(&server, &cs[0]).await;
    let dir = tempfile::tempdir().unwrap();
    let d = dest(dir.path(), &sha1_hex(&cs[0]));
    std::fs::create_dir_all(d.parent().unwrap()).unwrap();
    std::fs::write(part_of(&d), b"moitie").unwrap();
    download_assets_with(&index_of(&cs), dir.path(), Some(&server.uri()), |_| {}, &opts()).await.unwrap();
    assert_eq!(std::fs::read(&d).unwrap(), cs[0]);
    assert!(!part_of(&d).exists());
}

#[tokio::test]
async fn index_fetched_verified_and_saved() {
    let server = MockServer::start().await;
    let body =
        br#"{"objects":{"a/b.txt":{"hash":"da39a3ee5e6b4b0d3255bfef95601890afd80709","size":0}},"virtual":true}"#
            .to_vec();
    Mock::given(method("GET"))
        .and(path("/idx.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&server)
        .await;
    let r = AssetIndexRef {
        id: "17".into(),
        url: format!("{}/idx.json", server.uri()),
        sha1: sha1_hex(&body),
        size: body.len() as u64,
    };
    let dir = tempfile::tempdir().unwrap();
    let idx = fetch_asset_index(&r, dir.path()).await.unwrap();
    assert_eq!(idx.objects.len(), 1);
    assert!(idx.virtual_ && !idx.map_to_resources);
    assert_eq!(std::fs::read(dir.path().join("indexes/17.json")).unwrap(), body);
}

#[tokio::test]
async fn index_with_wrong_sha1_is_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/idx.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"{\"objects\":{}}".to_vec()))
        .mount(&server)
        .await;
    let r =
        AssetIndexRef { id: "17".into(), url: format!("{}/idx.json", server.uri()), sha1: "0".repeat(40), size: 14 };
    let dir = tempfile::tempdir().unwrap();
    let err = fetch_asset_index(&r, dir.path()).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }));
    assert!(!dir.path().join("indexes/17.json").exists());
}

#[tokio::test]
async fn objet_qui_ne_repond_pas_echoue_en_network_apres_les_tentatives() {
    let server = MockServer::start().await;
    let cs = contents(1);
    let h = obj(&cs[0]).0;
    Mock::given(method("GET"))
        .and(path(format!("/{}/{}", &h[..2], h)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(cs[0].clone()).set_delay(Duration::from_secs(5)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let client = crate::http::builder_with(Duration::from_secs(5), Duration::from_millis(200)).build().unwrap();
    let o = DownloadOptions { attempts: 2, ..opts() };
    let t = std::time::Instant::now();
    let err =
        download_assets_client(&client, &index_of(&cs), dir.path(), Some(&server.uri()), |_| {}, &o).await.unwrap_err();
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(matches!(&err, Error::Network(m) if m.contains("délai dépassé")), "{err:?}");
}
