use super::*;
use crate::loader::fabric::tests::{serve, vanilla};
use crate::mojang::versions::sha1_hex;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const A: &[u8] = b"jar-a";
const B: &[u8] = b"jar-b";
const C: &[u8] = b"jar-c";
const ID: &str = "quilt-loader-0.26.4-1.21.1";

/// Loader et hashed sur le Maven Quilt, intermediary sur le dépôt Fabric.
fn profile(server: &MockServer) -> Value {
    json!({
        "id": ID,
        "inheritsFrom": "1.21.1",
        "mainClass": "org.quiltmc.loader.impl.launch.knot.KnotClient",
        "arguments": {"game": [], "jvm": ["-DQuiltMcEmu=x"]},
        "libraries": [
            {"name": "org.quiltmc:quilt-loader:0.26.4", "url": format!("{}/quilt/", server.uri()), "sha1": sha1_hex(A)},
            {"name": "org.quiltmc:hashed:1.21.1", "url": format!("{}/quilt", server.uri())},
            {"name": "net.fabricmc:intermediary:1.21.1", "url": format!("{}/fabric/", server.uri()), "sha1": sha1_hex(C)}
        ]
    })
}

#[tokio::test]
async fn lists_versions_and_latest_stable() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v3/versions/loader/1.21.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"loader": {"separator": "-beta.", "build": 1, "version": "0.27.0-beta.1"}, "hashed": {}},
            {"loader": {"separator": ".", "build": 4, "version": "0.26.4"}, "hashed": {}},
            {"loader": {"version": "0.26.3"}}
        ])))
        .mount(&s)
        .await;
    let v = QuiltClient::with_meta_url(s.uri()).list_loader_versions("1.21.1").await.unwrap();
    assert_eq!(v.len(), 3);
    assert!(!v[0].stable);
    assert_eq!(latest_stable(&v).unwrap().version, "0.26.4");
    assert!(latest_stable(&[]).is_none());
}

#[tokio::test]
async fn fetches_profile() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v3/versions/loader/1.21.1/0.26.4/profile/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(profile(&s)))
        .mount(&s)
        .await;
    let got = QuiltClient::with_meta_url(s.uri()).fetch_profile("1.21.1", "0.26.4").await.unwrap();
    assert_eq!(got["id"], ID);
    assert_eq!(got["libraries"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn unknown_version_is_not_found_and_500_is_network() {
    let s = MockServer::start().await;
    let c = QuiltClient::with_meta_url(s.uri());
    assert!(matches!(c.fetch_profile("1.21.1", "9.9.9").await, Err(Error::NotFound(_))));
    assert!(matches!(c.list_loader_versions("0.0").await, Err(Error::NotFound(_))));
    let s2 = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&s2).await;
    let c2 = QuiltClient::with_meta_url(s2.uri());
    assert!(matches!(c2.list_loader_versions("1.21.1").await, Err(Error::Network(_))));
}

#[tokio::test]
async fn installs_three_libs_from_two_mavens_skipping_existing() {
    let s = MockServer::start().await;
    serve(&s, "/quilt/org/quiltmc/quilt-loader/0.26.4/quilt-loader-0.26.4.jar", A, 0).await;
    serve(&s, "/quilt/org/quiltmc/hashed/1.21.1/hashed-1.21.1.jar", B, 1).await;
    serve(&s, "/fabric/net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar", C, 1).await;

    let tmp = tempfile::tempdir().unwrap();
    let (libs, vers) = (tmp.path().join("libraries"), tmp.path().join("versions"));
    let existing = libs.join("org/quiltmc/quilt-loader/0.26.4/quilt-loader-0.26.4.jar");
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, A).unwrap();

    let inst = QuiltClient::with_meta_url(s.uri()).install(&profile(&s), &libs, &vers).await.unwrap();
    assert_eq!(inst.id, ID);
    assert_eq!(inst.json_path, vers.join(ID).join(format!("{ID}.json")));
    let written: Value = serde_json::from_slice(&std::fs::read(&inst.json_path).unwrap()).unwrap();
    assert_eq!(written["mainClass"], "org.quiltmc.loader.impl.launch.knot.KnotClient");
    assert_eq!(std::fs::read(libs.join("org/quiltmc/hashed/1.21.1/hashed-1.21.1.jar")).unwrap(), B);
    assert_eq!(std::fs::read(libs.join("net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar")).unwrap(), C);
    assert!(!inst.json_path.with_extension("json.tmp").exists());
}

#[tokio::test]
async fn bad_sha1_missing_lib_and_dead_host() {
    let s = MockServer::start().await;
    serve(&s, "/m/a/b/1/b-1.jar", B, 1).await;
    let tmp = tempfile::tempdir().unwrap();
    let (l, v) = (tmp.path().join("l"), tmp.path().join("v"));
    let c = QuiltClient::with_meta_url(s.uri());

    let bad =
        json!({"id": "x", "libraries": [{"name": "a:b:1", "url": format!("{}/m/", s.uri()), "sha1": "0".repeat(40)}]});
    let err = c.install(&bad, &l, &v).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert!(!v.join("x/x.json").exists());

    let missing = json!({"id": "x", "libraries": [{"name": "c:d:1", "url": format!("{}/m/", s.uri())}]});
    assert!(matches!(c.install(&missing, &l, &v).await, Err(Error::NotFound(_))));

    let dead = json!({"id": "x", "libraries": [{"name": "a:b:1", "url": "http://127.0.0.1:1/"}]});
    assert!(matches!(c.install(&dead, &l, &v).await, Err(Error::Network(_))));
}

#[tokio::test]
async fn rejects_dangerous_profile_id() {
    let tmp = tempfile::tempdir().unwrap();
    let c = QuiltClient::new();
    let p = json!({"id": "../evil", "libraries": []});
    assert!(matches!(c.install(&p, tmp.path(), tmp.path()).await, Err(Error::Invalid(_))));
    let p = json!({"id": "a/b", "libraries": []});
    assert!(matches!(c.install(&p, tmp.path(), tmp.path()).await, Err(Error::Invalid(_))));
}

#[test]
fn merges_with_vanilla() {
    let p = json!({
        "id": ID,
        "inheritsFrom": "1.21.1",
        "mainClass": "org.quiltmc.loader.impl.launch.knot.KnotClient",
        "arguments": {"game": ["--quilt"], "jvm": ["-DQuiltMcEmu=x"]},
        "libraries": [
            {"name": "org.quiltmc:quilt-loader:0.26.4", "url": "http://x"},
            {"name": "org.ow2.asm:asm:9.7", "url": "http://x"}
        ]
    });
    let m = merge_with_vanilla(&vanilla(), &p);
    assert_eq!(m.id, ID);
    assert_eq!(m.inherits_from, "1.21.1");
    assert_eq!(m.main_class, "org.quiltmc.loader.impl.launch.knot.KnotClient");
    let names: Vec<&str> = m.libraries.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["org.quiltmc:quilt-loader:0.26.4", "org.ow2.asm:asm:9.7", "com.google:guava:31"]);
    assert_eq!(m.jvm_args, vec![json!("-Xss1M"), json!("-DQuiltMcEmu=x")]);
    assert_eq!(m.game_args, vec![json!("--demo"), json!("--quilt")]);
    assert_eq!(m.java_version.unwrap().major_version, 21);
}
