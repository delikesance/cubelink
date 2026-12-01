use super::*;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const UA: &str = "cubelink/0.1 (test)";

fn client(s: &MockServer) -> ModrinthClient {
    ModrinthClient::with_base_url(s.uri(), UA)
}

fn version_json() -> serde_json::Value {
    json!({
        "id": "v1", "project_id": "p1", "version_number": "1.2.3",
        "game_versions": ["1.21.1"], "loaders": ["neoforge"],
        "files": [{"url":"https://cdn/x.jar","filename":"x.jar","primary":true,"size":42,
                   "hashes":{"sha1":"aa","sha512":"bb"}}],
        "dependencies": [{"project_id":"p2","version_id":null,"dependency_type":"required"}]
    })
}

#[tokio::test]
async fn silent_api_server_fails_with_network_error_instead_of_hanging() {
    use super::super::http::Timeouts;
    use tokio::io::AsyncReadExt;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((mut sock, _)) = l.accept().await {
            let mut b = [0u8; 2048];
            let _ = sock.read(&mut b).await;
            held.push(sock);
        }
    });
    let t = Timeouts {
        connect: std::time::Duration::from_secs(2),
        read: std::time::Duration::from_millis(300),
        total: Some(std::time::Duration::from_millis(500)),
    };
    let c = ModrinthClient::with_timeouts(format!("http://{addr}"), UA, t);
    let start = std::time::Instant::now();
    let r = tokio::time::timeout(std::time::Duration::from_secs(5), c.versions_from_hashes(&["aa".to_string()])).await;
    assert!(matches!(r, Ok(Err(Error::Network(_)))), "{r:?}");
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}

#[tokio::test]
async fn search_sends_exact_facets_and_parses() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search"))
        .and(query_param("query", "create"))
        .and(query_param("facets", r#"[["versions:1.21.1"],["categories:neoforge"],["project_type:mod"]]"#))
        .and(query_param("limit", "5"))
        .and(query_param("offset", "10"))
        .and(wiremock::matchers::header("User-Agent", UA))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "hits": [{"project_id":"p1","slug":"create","title":"Create","description":"d",
                      "downloads":9,"icon_url":null,"author":"simibubi"}],
            "total_hits": 1, "offset": 10, "limit": 5
        })))
        .expect(1)
        .mount(&s)
        .await;
    let f = SearchFilters {
        minecraft_version: Some("1.21.1".into()),
        loaders: vec!["neoforge".into()],
        project_type: Some("mod".into()),
        limit: Some(5),
        offset: Some(10),
        sort: None,
    };
    let r = client(&s).search("create", &f).await.unwrap();
    assert_eq!(r.total_hits, 1);
    assert_eq!(r.hits[0].slug, "create");
    assert_eq!(r.hits[0].downloads, 9);
    assert!(r.hits[0].icon_url.is_none());
    assert_eq!(r.hits[0].author, "simibubi");
}

#[tokio::test]
async fn project_versions_uses_json_arrays() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/project/p1/version"))
        .and(query_param("game_versions", r#"["1.21.1"]"#))
        .and(query_param("loaders", r#"["neoforge"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([version_json()])))
        .expect(1)
        .mount(&s)
        .await;
    let v = client(&s).project_versions("p1", Some("1.21.1"), Some(Loader::NeoForge)).await.unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].version_number, "1.2.3");
    assert_eq!(v[0].files[0].hashes.sha512, "bb");
    assert!(v[0].files[0].primary);
    assert_eq!(v[0].dependencies[0].dependency_type, "required");
    assert_eq!(v[0].dependencies[0].version_id, None);
}

#[tokio::test]
async fn project_404_is_not_found() {
    let s = MockServer::start().await;
    let err = client(&s).project_versions("nope", None, None).await.unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err:?}");
}

#[tokio::test]
async fn version_from_hash_found() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/version_file/aa"))
        .and(query_param("algorithm", "sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(version_json()))
        .mount(&s)
        .await;
    let v = client(&s).version_from_hash("aa").await.unwrap().unwrap();
    assert_eq!(v.project_id, "p1");
}

#[tokio::test]
async fn version_from_hash_absent_is_none() {
    let s = MockServer::start().await;
    assert_eq!(client(&s).version_from_hash("zz").await.unwrap(), None);
}

#[tokio::test]
async fn versions_from_hashes_batch() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .and(body_json(json!({"hashes": ["aa", "zz"], "algorithm": "sha1"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"aa": version_json()})))
        .expect(1)
        .mount(&s)
        .await;
    let m = client(&s).versions_from_hashes(&["aa".to_string(), "zz".to_string()]).await.unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(m["aa"].id, "v1");
    assert!(!m.contains_key("zz"));
    assert!(client(&s).versions_from_hashes(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn rate_limit_mentions_wait() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "17"))
        .mount(&s)
        .await;
    match client(&s).search("x", &SearchFilters::default()).await.unwrap_err() {
        Error::Network(m) => assert!(m.contains("17"), "{m}"),
        e => panic!("{e:?}"),
    }
}

#[tokio::test]
async fn server_error_is_network() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/search")).respond_with(ResponseTemplate::new(500)).mount(&s).await;
    let err = client(&s).search("x", &SearchFilters::default()).await.unwrap_err();
    assert!(matches!(err, Error::Network(_)), "{err:?}");
}

#[tokio::test]
async fn invalid_json_is_network() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{oops"))
        .mount(&s)
        .await;
    let err = client(&s).search("x", &SearchFilters::default()).await.unwrap_err();
    assert!(matches!(err, Error::Network(_)), "{err:?}");
}

#[tokio::test]
async fn search_sort_and_single_version() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search"))
        .and(query_param("index", "downloads"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [], "total_hits": 0})))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/version/v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(version_json()))
        .expect(1)
        .mount(&s)
        .await;
    let f = SearchFilters { sort: Some("downloads".into()), ..Default::default() };
    assert!(client(&s).search("x", &f).await.unwrap().hits.is_empty());
    let v = client(&s).version("v1").await.unwrap();
    assert_eq!(v.id, "v1");
    assert_eq!(v.date_published, "");
    assert!(matches!(client(&s).version("zz").await, Err(Error::NotFound(_))));
}

#[test]
fn facets_empty_and_vanilla() {
    assert_eq!(facets(&SearchFilters::default()), None);
    assert_eq!(facets(&SearchFilters { loaders: vec![], ..Default::default() }), None);
}

#[test]
fn facets_loaders_form_an_or_group() {
    let f = SearchFilters {
        minecraft_version: Some("1.20.1".into()),
        loaders: vec!["quilt".into(), "fabric".into()],
        project_type: Some("mod".into()),
        ..Default::default()
    };
    assert_eq!(
        facets(&f).unwrap(),
        r#"[["versions:1.20.1"],["categories:quilt","categories:fabric"],["project_type:mod"]]"#
    );
    let f = SearchFilters { loaders: vec!["fabric".into()], ..Default::default() };
    assert_eq!(facets(&f).unwrap(), r#"[["categories:fabric"]]"#);
}
