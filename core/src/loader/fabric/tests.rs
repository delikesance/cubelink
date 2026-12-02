use super::*;
use crate::mojang::versions::sha1_hex;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const A: &[u8] = b"jar-a";
const B: &[u8] = b"jar-b";
const C: &[u8] = b"jar-c";

fn profile(server: &MockServer) -> Value {
    json!({
        "id": "fabric-loader-0.16.5-1.21.1",
        "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "arguments": {"game": [], "jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main "]},
        "libraries": [
            {"name": "net.fabricmc:fabric-loader:0.16.5", "url": format!("{}/maven/", server.uri()), "sha1": sha1_hex(A)},
            {"name": "org.ow2.asm:asm:9.7", "url": format!("{}/maven", server.uri())},
            {"name": "net.fabricmc:intermediary:1.21.1", "url": format!("{}/maven/", server.uri()), "sha1": sha1_hex(C)}
        ]
    })
}

pub(in crate::loader) fn vanilla() -> VersionJson {
    serde_json::from_value(json!({
        "id": "1.21.1",
        "mainClass": "net.minecraft.client.main.Main",
        "assetIndex": {"id":"17","url":"u","sha1":"aa","size":1},
        "downloads": {"client": {"url":"u","sha1":"bb","size":2}},
        "libraries": [{"name":"org.ow2.asm:asm:9.7"}, {"name":"com.google:guava:31"}],
        "arguments": {"game": ["--demo"], "jvm": ["-Xss1M"]},
        "javaVersion": {"component":"java-runtime-delta","majorVersion":21}
    }))
    .unwrap()
}

pub(in crate::loader) async fn serve(server: &MockServer, p: &str, body: &[u8], expect: u64) {
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .expect(expect)
        .mount(server)
        .await;
}

#[tokio::test]
async fn lists_versions_and_latest_stable() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"loader": {"version": "0.17.0-beta.1", "stable": false}, "intermediary": {}},
            {"loader": {"version": "0.16.5", "stable": true}, "intermediary": {}},
            {"loader": {"version": "0.16.4", "stable": true}}
        ])))
        .mount(&s)
        .await;
    let c = FabricClient::with_meta_url(s.uri());
    let v = c.list_loader_versions("1.21.1").await.unwrap();
    assert_eq!(v.len(), 3);
    assert!(!v[0].stable);
    assert_eq!(latest_stable(&v).unwrap().version, "0.16.5");
    assert!(latest_stable(&[]).is_none());
}

#[tokio::test]
async fn fetches_profile() {
    let s = MockServer::start().await;
    let p = profile(&s);
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1/0.16.5/profile/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(p.clone()))
        .mount(&s)
        .await;
    let got = FabricClient::with_meta_url(s.uri()).fetch_profile("1.21.1", "0.16.5").await.unwrap();
    assert_eq!(got["id"], "fabric-loader-0.16.5-1.21.1");
    assert_eq!(got["inheritsFrom"], "1.21.1");
    assert_eq!(got["libraries"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn unknown_version_is_not_found() {
    let s = MockServer::start().await;
    let c = FabricClient::with_meta_url(s.uri());
    assert!(matches!(c.fetch_profile("1.21.1", "9.9.9").await, Err(Error::NotFound(_))));
    assert!(matches!(c.list_loader_versions("0.0").await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn server_error_is_network() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&s).await;
    let c = FabricClient::with_meta_url(s.uri());
    assert!(matches!(c.list_loader_versions("1.21.1").await, Err(Error::Network(_))));
}

#[tokio::test]
async fn installs_three_libs_skipping_existing() {
    let s = MockServer::start().await;
    // fabric-loader déjà présent et valide : aucune requête attendue.
    serve(&s, "/maven/net/fabricmc/fabric-loader/0.16.5/fabric-loader-0.16.5.jar", A, 0).await;
    serve(&s, "/maven/org/ow2/asm/asm/9.7/asm-9.7.jar", B, 1).await;
    serve(&s, "/maven/net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar", C, 1).await;

    let tmp = tempfile::tempdir().unwrap();
    let (libs, vers) = (tmp.path().join("libraries"), tmp.path().join("versions"));
    let existing = libs.join("net/fabricmc/fabric-loader/0.16.5/fabric-loader-0.16.5.jar");
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, A).unwrap();

    let c = FabricClient::with_meta_url(s.uri());
    let inst = c.install(&profile(&s), &libs, &vers).await.unwrap();
    assert_eq!(inst.id, "fabric-loader-0.16.5-1.21.1");
    assert_eq!(inst.json_path, vers.join("fabric-loader-0.16.5-1.21.1").join("fabric-loader-0.16.5-1.21.1.json"));
    let written: Value = serde_json::from_slice(&std::fs::read(&inst.json_path).unwrap()).unwrap();
    assert_eq!(written["mainClass"], "net.fabricmc.loader.impl.launch.knot.KnotClient");
    assert_eq!(std::fs::read(libs.join("org/ow2/asm/asm/9.7/asm-9.7.jar")).unwrap(), B);
    assert_eq!(std::fs::read(libs.join("net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar")).unwrap(), C);
    assert!(!inst.json_path.with_extension("json.tmp").exists());
    // wiremock vérifie les `expect` au drop du serveur.
}

#[tokio::test]
async fn corrupted_existing_lib_is_redownloaded_and_bad_sha1_rejected() {
    let s = MockServer::start().await;
    serve(&s, "/maven/net/fabricmc/fabric-loader/0.16.5/fabric-loader-0.16.5.jar", A, 1).await;
    let p = json!({
        "id": "fabric-loader-0.16.5-1.21.1",
        "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.5", "url": format!("{}/maven/", s.uri()), "sha1": sha1_hex(A)}]
    });
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("l/net/fabricmc/fabric-loader/0.16.5/fabric-loader-0.16.5.jar");
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::write(&dest, b"corrompu").unwrap();
    let c = FabricClient::with_meta_url(s.uri());
    c.install(&p, &tmp.path().join("l"), &tmp.path().join("v")).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), A);

    let bad = json!({
        "id": "x",
        "libraries": [{"name": "a:b:1", "url": format!("{}/maven/", s.uri()), "sha1": "0".repeat(40)}]
    });
    serve(&s, "/maven/a/b/1/b-1.jar", B, 1).await;
    let err = c.install(&bad, &tmp.path().join("l"), &tmp.path().join("v")).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert!(!tmp.path().join("v/x/x.json").exists());
}

#[tokio::test]
async fn missing_lib_404_is_not_found_and_unreachable_is_network() {
    let s = MockServer::start().await;
    let p = json!({"id": "x", "libraries": [{"name": "a:b:1", "url": format!("{}/maven/", s.uri())}]});
    let tmp = tempfile::tempdir().unwrap();
    let c = FabricClient::with_meta_url(s.uri());
    let err = c.install(&p, &tmp.path().join("l"), &tmp.path().join("v")).await.unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err:?}");

    let dead = json!({"id": "x", "libraries": [{"name": "a:b:1", "url": "http://127.0.0.1:1/"}]});
    let err = c.install(&dead, &tmp.path().join("l"), &tmp.path().join("v")).await.unwrap_err();
    assert!(matches!(err, Error::Network(_)), "{err:?}");
}

#[tokio::test]
async fn rejects_dangerous_profile_id() {
    let tmp = tempfile::tempdir().unwrap();
    let c = FabricClient::new();
    let p = json!({"id": "../evil", "libraries": []});
    assert!(matches!(c.install(&p, tmp.path(), tmp.path()).await, Err(Error::Invalid(_))));
}

#[test]
fn merges_with_vanilla() {
    let s_uri = "http://x";
    let p = json!({
        "id": "fabric-loader-0.16.5-1.21.1",
        "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "arguments": {"game": ["--fabric"], "jvm": ["-DFabricMcEmu=x"]},
        "libraries": [
            {"name": "net.fabricmc:fabric-loader:0.16.5", "url": s_uri},
            {"name": "org.ow2.asm:asm:9.7", "url": s_uri}
        ]
    });
    let m = merge_with_vanilla(&vanilla(), &p);
    assert_eq!(m.id, "fabric-loader-0.16.5-1.21.1");
    assert_eq!(m.inherits_from, "1.21.1");
    assert_eq!(m.main_class, "net.fabricmc.loader.impl.launch.knot.KnotClient");
    let names: Vec<&str> = m.libraries.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["net.fabricmc:fabric-loader:0.16.5", "org.ow2.asm:asm:9.7", "com.google:guava:31"]);
    assert_eq!(m.jvm_args, vec![json!("-Xss1M"), json!("-DFabricMcEmu=x")]);
    assert_eq!(m.game_args, vec![json!("--demo"), json!("--fabric")]);
    assert_eq!(m.asset_index.id, "17");
    assert_eq!(m.downloads.client.sha1, "bb");
    assert_eq!(m.java_version.unwrap().major_version, 21);
}

#[test]
fn merge_without_arguments_in_profile() {
    let p = json!({"id": "f", "mainClass": "K", "libraries": []});
    let m = merge_with_vanilla(&vanilla(), &p);
    assert_eq!(m.main_class, "K");
    assert_eq!(m.libraries.len(), 2);
    assert_eq!(m.jvm_args, vec![json!("-Xss1M")]);
    assert_eq!(m.inherits_from, "1.21.1");
}

#[tokio::test]
async fn serveur_qui_ne_repond_pas_echoue_en_network() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]").set_delay(std::time::Duration::from_secs(5)))
        .mount(&s)
        .await;
    let mut c = FabricClient::with_meta_url(s.uri());
    c.http = crate::http::builder_with(std::time::Duration::from_secs(5), std::time::Duration::from_millis(200))
        .build()
        .unwrap();
    let t = std::time::Instant::now();
    let err = c.list_loader_versions("1.21.1").await.unwrap_err();
    assert!(t.elapsed() < std::time::Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(matches!(&err, Error::Network(m) if m.contains("délai dépassé")), "{err:?}");
}
