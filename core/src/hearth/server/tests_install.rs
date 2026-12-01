//! Tests de l'installation du serveur.

use super::install_types::RECORD_FILE;
use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Serveur HTTP simulé : manifeste, JSON de version, jar serveur, API Fabric.
async fn mock_world(server: &MockServer, jar: &[u8]) -> ServerSources {
    let jar_sha = sha1_hex(jar);
    let version_json = serde_json::json!({
        "downloads": {"server": {"url": format!("{}/dl/server.jar", server.uri()), "sha1": jar_sha, "size": jar.len()}},
        "javaVersion": {"majorVersion": 21}
    })
    .to_string();
    let manifest = serde_json::json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{"id": "1.21.1", "type": "release", "url": format!("{}/v/1.21.1.json", server.uri()),
                      "sha1": sha1_hex(version_json.as_bytes()), "releaseTime": "2024-08-08T12:00:00+00:00"}]
    });
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v/1.21.1.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(version_json))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dl/server.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(jar.to_vec()))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"loader": {"version": "0.17.0-beta", "stable": false}},
            {"loader": {"version": "0.16.5", "stable": true}}
        ])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/installer"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{"version": "1.0.1", "stable": true}])),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1/0.16.5/1.0.1/server/jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK-fabric-launcher".to_vec()))
        .mount(server)
        .await;
    ServerSources {
        manifest_url: format!("{}/manifest.json", server.uri()),
        fabric_meta_url: server.uri(),
        quilt_meta_url: server.uri(),
        quilt_maven_url: server.uri(),
    }
}

fn request(dir: &Path, cache: Option<PathBuf>, loader: Loader, version: &str) -> InstallRequest {
    InstallRequest {
        dir: dir.to_path_buf(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader, version: version.into() },
        java_root: dir.join("java-inexistant"),
        java_override: None,
        jar_cache: cache,
        progress: None,
    }
}

#[tokio::test]
async fn vanilla_install_is_verified_cached_and_idempotent() {
    let server = MockServer::start().await;
    let jar = b"PK-fake-server-jar".to_vec();
    let sources = mock_world(&server, &jar).await;
    let installer = ServerInstaller::with_sources(sources);
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("server");
    let cache = t.path().join("cache");
    let rec = installer.install(&request(&dir, Some(cache.clone()), Loader::Vanilla, "")).await.unwrap();
    assert_eq!(rec.key, "vanilla-1.21.1-");
    assert_eq!(rec.java_major, 21);
    assert_eq!(rec.args, vec!["-jar", "server.jar", "nogui"]);
    assert_eq!(std::fs::read(dir.join("server.jar")).unwrap(), jar);
    assert_eq!(std::fs::read(cache.join(format!("server-{}.jar", sha1_hex(&jar)))).unwrap(), jar);

    // Le monde et la configuration survivent ; une installation valide est rendue telle quelle (sans réseau).
    std::fs::write(dir.join("server.properties"), "motd=x\n").unwrap();
    let before = server.received_requests().await.unwrap().len();
    let again = installer.install(&request(&dir, Some(cache.clone()), Loader::Vanilla, "")).await.unwrap();
    assert_eq!(again, rec);
    assert_eq!(server.received_requests().await.unwrap().len(), before);

    // Jar absent : réinstallation depuis le cache, sans télécharger le jar.
    std::fs::remove_file(dir.join("server.jar")).unwrap();
    installer.install(&request(&dir, Some(cache), Loader::Vanilla, "")).await.unwrap();
    assert_eq!(std::fs::read(dir.join("server.jar")).unwrap(), jar);
    let jar_downloads =
        server.received_requests().await.unwrap().iter().filter(|r| r.url.path() == "/dl/server.jar").count();
    assert_eq!(jar_downloads, 1);
    assert_eq!(std::fs::read_to_string(dir.join("server.properties")).unwrap(), "motd=x\n");
}

#[tokio::test]
async fn vanilla_install_rejects_corrupted_jar() {
    let server = MockServer::start().await;
    let sources = mock_world(&server, b"PK-good").await;
    // Le jar servi n'est pas celui annoncé.
    server.reset().await;
    let jar_sha = sha1_hex(b"PK-good");
    let vj = serde_json::json!({"downloads": {"server": {"url": format!("{}/dl/server.jar", server.uri()), "sha1": jar_sha, "size": 7}}}).to_string();
    let manifest = serde_json::json!({"latest": {"release": "1.21.1", "snapshot": "1.21.1"}, "versions": [
            {"id": "1.21.1", "type": "release", "url": format!("{}/v/1.21.1.json", server.uri()), "sha1": sha1_hex(vj.as_bytes()), "releaseTime": "2024-08-08T12:00:00+00:00"}]});
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v/1.21.1.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(vj))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dl/server.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK-evil".to_vec()))
        .mount(&server)
        .await;
    let t = tempfile::tempdir().unwrap();
    let err = ServerInstaller::with_sources(sources)
        .install(&request(&t.path().join("s"), None, Loader::Vanilla, ""))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err}");
    assert!(!t.path().join("s").join("server.jar").exists());
    assert!(!t.path().join("s").join(RECORD_FILE).exists());
}

#[tokio::test]
async fn fabric_install_resolves_latest_stable() {
    let server = MockServer::start().await;
    let jar = b"PK-vanilla".to_vec();
    let sources = mock_world(&server, &jar).await;
    let installer = ServerInstaller::with_sources(sources);
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("server");
    let rec = installer.install(&request(&dir, None, Loader::Fabric, "")).await.unwrap();
    assert_eq!(rec.loader_version, "0.16.5");
    assert_eq!(rec.key, "fabric-1.21.1-0.16.5");
    assert_eq!(rec.args, vec!["-jar", "fabric-server-launch.jar", "nogui"]);
    assert_eq!(std::fs::read(dir.join("fabric-server-launch.jar")).unwrap(), b"PK-fabric-launcher");
    assert_eq!(std::fs::read(dir.join("server.jar")).unwrap(), jar);
    assert_eq!(
        std::fs::read_to_string(dir.join("fabric-server-launcher.properties")).unwrap(),
        "serverJar=server.jar\n"
    );
    // Changer de loader retire les jars de l'ancien et garde le reste.
    std::fs::create_dir_all(dir.join("world")).unwrap();
    std::fs::write(dir.join("world").join("level.dat"), "x").unwrap();
    let rec2 = installer.install(&request(&dir, None, Loader::Vanilla, "")).await.unwrap();
    assert_eq!(rec2.key, "vanilla-1.21.1-");
    assert!(!dir.join("fabric-server-launch.jar").exists());
    assert!(!dir.join("fabric-server-launcher.properties").exists());
    assert!(dir.join("world").join("level.dat").is_file());
}

#[tokio::test]
async fn bad_versions_are_refused_before_any_request() {
    let t = tempfile::tempdir().unwrap();
    let inst = ServerInstaller::with_sources(ServerSources {
        manifest_url: "http://127.0.0.1:1/m".into(),
        ..ServerSources::default()
    });
    let mut req = request(t.path(), None, Loader::Vanilla, "");
    req.minecraft = "../evil".into();
    assert!(matches!(inst.install(&req).await, Err(Error::Invalid(_))));
    let mut req = request(t.path(), None, Loader::Fabric, "a/b");
    req.minecraft = "1.21.1".into();
    assert!(matches!(inst.install(&req).await, Err(Error::Invalid(_))));
}

// --- Pilotage avec un faux serveur (script shell) ---------------------------------------------------------
