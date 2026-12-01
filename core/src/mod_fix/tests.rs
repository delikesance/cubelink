//! Tests de `mod_fix` : plan, résolution des dépendances et mises à jour.

use super::*;
use crate::mod_meta::tests::zip_bytes;
use crate::providers::curseforge_api::CfApi;
use crate::providers::modrinth_api::ModrinthClient;
use serde_json::json;
use sha2::{Digest, Sha512};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(super) fn providers(mr: &MockServer, cf: &MockServer) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base(cf.uri(), "k"),
        allow_loopback: true,
    }
}

pub(super) struct Env {
    pub(super) _d: tempfile::TempDir,
    pub(super) store: PathBuf,
    pub(super) index: StoreIndex,
    pub(super) game: PathBuf,
}

pub(super) fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(store.join("index.sqlite")).unwrap();
    let game = d.path().join("inst").join("minecraft");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    Env { _d: d, store, index, game }
}

pub(super) fn dlo() -> DlOptions {
    DlOptions { attempts: 1, ..Default::default() }
}

pub(super) fn fab(id: &str, version: &str, extra: &str) -> Vec<u8> {
    format!(r#"{{"id":"{id}","version":"{version}","name":"{}"{extra}}}"#, id.to_uppercase()).into_bytes()
}

pub(super) fn fabjar(id: &str, version: &str, extra: &str) -> Vec<u8> {
    zip_bytes(&[("fabric.mod.json", &fab(id, version, extra))])
}

pub(super) fn put(e: &Env, name: &str, bytes: &[u8]) {
    std::fs::write(e.game.join("mods").join(name), bytes).unwrap();
}

pub(super) fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

pub(super) fn mr_version(
    s: &MockServer,
    id: &str,
    project: &str,
    number: &str,
    file: &str,
    body: &[u8],
    deps: serde_json::Value,
) -> serde_json::Value {
    json!({"id": id, "project_id": project, "name": id, "version_number": number, "date_published": "2024-01-01T00:00:00Z",
               "game_versions": ["1.21.1"], "loaders": ["fabric"],
               "files": [{"url": format!("{}/cdn/{file}", s.uri()), "filename": file, "primary": true, "size": body.len(),
                          "hashes": {"sha1": "", "sha512": sha512(body)}}],
               "dependencies": deps})
}

pub(super) async fn serve(s: &MockServer, p: &str, body: &[u8]) {
    Mock::given(method("GET"))
        .and(path(p.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .mount(s)
        .await;
}

pub(super) async fn project_versions(s: &MockServer, project: &str, versions: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{project}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(versions))
        .mount(s)
        .await;
}

pub(super) async fn known_hashes(s: &MockServer, entries: serde_json::Value) {
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries))
        .mount(s)
        .await;
}

pub(super) async fn no_cf_fingerprints(s: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints/432"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"exactMatches": []}})))
        .mount(s)
        .await;
}

pub(super) fn sha1_of(e: &Env, name: &str) -> String {
    crate::mojang::versions::sha1_hex(&std::fs::read(e.game.join("mods").join(name)).unwrap())
}

pub(super) async fn run_plan(e: &Env, mr: &MockServer, cf: &MockServer) -> PreparedFix {
    plan(&providers(mr, cf), "1.21.1", Loader::Fabric, &e.game, &e.store, &e.index, &dlo(), &|_, _, _| {})
        .await
        .unwrap()
}

pub(super) fn listing(e: &Env) -> Vec<(String, u64)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, u64)>) {
        for en in std::fs::read_dir(dir).unwrap().flatten() {
            let p = en.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push((p.strip_prefix(base).unwrap().display().to_string(), p.metadata().unwrap().len()));
            }
        }
    }
    let mut out = Vec::new();
    let root = e.game.parent().unwrap();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[tokio::test]
async fn reactivates_disabled_jar_offline() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"fabric-api":">=0.100"}"#));
    put(&e, "fabric-api-0.110.jar.disabled", &fabjar("fabric-api", "0.110.0", ""));
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    let a = &p.plan.actions[0];
    assert_eq!(
        (a.kind.as_str(), a.title.as_str(), a.file.as_deref()),
        ("enable", "Réactiver FABRIC-API", Some("fabric-api-0.110.jar"))
    );
    assert_eq!(a.issue_files, vec!["a.jar"]);
    assert!(p.plan.unresolved.is_empty());
    assert!(mr.received_requests().await.unwrap().is_empty());
    let r =
        apply(&p, std::slice::from_ref(&a.id), &e.game, &e.store, &e.index, "1.21.1", Loader::Fabric, &|_, _, _| {})
            .unwrap();
    assert_eq!(r.applied.len(), 1);
    assert!(r.check.issues.is_empty(), "{:?}", r.check);
    assert!(e.game.join("mods/fabric-api-0.110.jar").is_file());
}

#[tokio::test]
async fn installs_missing_dependency_from_requirer_version_dependencies() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"fabric-api":"*"}"#));
    let api = fabjar("fabric-api", "0.110.0", "");
    let a_version = mr_version(
        &mr,
        "va",
        "AAA",
        "1.0",
        "a.jar",
        b"x",
        json!([{"project_id": "FAPI", "version_id": null, "dependency_type": "required"}]),
    );
    known_hashes(&mr, json!({ sha1_of(&e, "a.jar"): a_version })).await;
    Mock::given(method("GET"))
        .and(path("/v2/project/FAPI"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "FAPI", "slug": "fabric-api"})))
        .mount(&mr)
        .await;
    project_versions(
        &mr,
        "FAPI",
        json!([mr_version(&mr, "vf", "FAPI", "0.110.0", "fabric-api-0.110.0.jar", &api, json!([]))]),
    )
    .await;
    serve(&mr, "/cdn/fabric-api-0.110.0.jar", &api).await;
    no_cf_fingerprints(&cf).await;
    let before = listing(&e);
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    let a = &p.plan.actions[0];
    assert_eq!(
        (a.kind.as_str(), a.title.as_str(), a.source.as_deref()),
        ("install", "Installer FABRIC-API 0.110.0 (Modrinth)", Some("modrinth"))
    );
    assert_eq!(a.detail.as_deref(), Some("Requis par A."));
    assert_eq!(a.issue_files, vec!["a.jar"]);
    // Le plan n'a rien écrit dans l'instance.
    assert_eq!(listing(&e), before);

    let r =
        apply(&p, std::slice::from_ref(&a.id), &e.game, &e.store, &e.index, "1.21.1", Loader::Fabric, &|_, _, _| {})
            .unwrap();
    assert_eq!(r.applied.len(), 1, "{:?}", r.failed);
    assert!(r.check.issues.is_empty());
    assert_eq!(
        mods::read_provenance(&e.game)["fabric-api-0.110.0.jar"],
        Provenance { source: "modrinth".into(), id: "FAPI".into() }
    );
    let bid = r.backup_id.clone().unwrap();
    // `mods::list` ne voit pas le dossier de sauvegarde.
    assert!(mods::list(&e.game).unwrap().iter().all(|m| m.file.ends_with(".jar")));
    undo(&e.game, &bid, &e.index, "1.21.1", Loader::Fabric).unwrap();
    assert_eq!(listing(&e), before);
}

#[tokio::test]
async fn slug_fallback_when_requirer_is_unknown() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"lib-x":"*"}"#));
    let lib = fabjar("lib-x", "2.0", "");
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    project_versions(&mr, "lib-x", json!([mr_version(&mr, "vl", "LIBX", "2.0", "lib-x.jar", &lib, json!([]))])).await;
    serve(&mr, "/cdn/lib-x.jar", &lib).await;
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    assert_eq!(p.plan.actions[0].title, "Installer LIB-X 2.0 (Modrinth)");
}

#[tokio::test]
async fn candidate_that_does_not_provide_the_id_is_refused() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"lib-x":"*"}"#));
    let wrong = fabjar("something-else", "2.0", "");
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    project_versions(&mr, "lib-x", json!([mr_version(&mr, "vl", "LIBX", "2.0", "x.jar", &wrong, json!([]))])).await;
    serve(&mr, "/cdn/x.jar", &wrong).await;
    let p = run_plan(&e, &mr, &cf).await;
    assert!(p.plan.actions.is_empty(), "{:?}", p.plan);
    assert_eq!(p.plan.unresolved.len(), 1);
    assert_eq!(
        p.plan.unresolved[0].reason,
        "Aucune version compatible avec Minecraft 1.21.1 (fabric) sur Modrinth ni CurseForge."
    );
    assert_eq!(p.plan.unresolved[0].file, "a.jar");
}

#[tokio::test]
async fn updates_too_old_provider_and_roundtrips() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"flywheel":">=1.0"}"#));
    put(&e, "fly-0.9.jar", &fabjar("flywheel", "0.9", ""));
    mods::record_provenance(
        &e.game,
        &[("fly-0.9.jar".into(), Provenance { source: "modrinth".into(), id: "FLY".into() })],
    )
    .unwrap();
    let new = fabjar("flywheel", "1.2", "");
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    project_versions(&mr, "FLY", json!([mr_version(&mr, "v2", "FLY", "1.2", "fly-1.2.jar", &new, json!([]))])).await;
    serve(&mr, "/cdn/fly-1.2.jar", &new).await;
    let before = listing(&e);
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    let a = &p.plan.actions[0];
    assert_eq!(
        (a.kind.as_str(), a.title.as_str(), a.file.as_deref()),
        ("update", "Mettre à jour FLYWHEEL vers 1.2 (Modrinth)", Some("fly-0.9.jar"))
    );
    let r =
        apply(&p, std::slice::from_ref(&a.id), &e.game, &e.store, &e.index, "1.21.1", Loader::Fabric, &|_, _, _| {})
            .unwrap();
    assert!(r.check.issues.is_empty(), "{:?}", r.check);
    assert!(!e.game.join("mods/fly-0.9.jar").exists() && e.game.join("mods/fly-1.2.jar").is_file());
    assert!(!mods::read_provenance(&e.game).contains_key("fly-0.9.jar"));
    assert!(e.game.join("mods").join(BACKUP_DIR).join(r.backup_id.clone().unwrap()).join("fly-0.9.jar").is_file());
    let c = undo(&e.game, &r.backup_id.unwrap(), &e.index, "1.21.1", Loader::Fabric).unwrap();
    assert_eq!(c.issues.len(), 1);
    assert_eq!(listing(&e), before);
    assert_eq!(mods::read_provenance(&e.game)["fly-0.9.jar"].id, "FLY");
}

/// Cas réel (Iris / Sodium sur Minecraft 26.1) : la dépendance n'a pas de version assez récente pour ce Minecraft,
/// alors on prend une version du mod qui l'exige qui accepte la dépendance installée.
#[tokio::test]
async fn downgrades_requirer_when_provider_cannot_be_updated() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    let iris_new = fabjar("iris", "1.11.4", r#","depends":{"sodium":"0.9.x"}"#);
    put(&e, "iris-1.11.4.jar", &iris_new);
    put(&e, "sodium-0.8.9.jar", &fabjar("sodium", "0.8.9", ""));
    mods::record_provenance(
        &e.game,
        &[
            ("iris-1.11.4.jar".into(), Provenance { source: "modrinth".into(), id: "IRIS".into() }),
            ("sodium-0.8.9.jar".into(), Provenance { source: "modrinth".into(), id: "SOD".into() }),
        ],
    )
    .unwrap();
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    // Sodium : rien de plus récent pour ce Minecraft (la seule version est celle installée).
    project_versions(&mr, "SOD", json!([mr_version(&mr, "s1", "SOD", "0.8.9", "sodium-0.8.9.jar", b"x", json!([]))]))
        .await;
    let iris_old = fabjar("iris", "1.10.9", r#","depends":{"sodium":"0.8.x"}"#);
    project_versions(
        &mr,
        "IRIS",
        json!([
            mr_version(&mr, "i2", "IRIS", "1.11.4", "iris-1.11.4.jar", &iris_new, json!([])),
            mr_version(&mr, "i1", "IRIS", "1.10.9", "iris-1.10.9.jar", &iris_old, json!([])),
        ]),
    )
    .await;
    serve(&mr, "/cdn/iris-1.10.9.jar", &iris_old).await;
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    assert!(p.plan.unresolved.is_empty(), "{:?}", p.plan.unresolved);
    let a = &p.plan.actions[0];
    assert_eq!(
        (a.kind.as_str(), a.title.as_str(), a.file.as_deref()),
        ("update", "Revenir à IRIS 1.10.9 (Modrinth)", Some("iris-1.11.4.jar"))
    );
    let r =
        apply(&p, std::slice::from_ref(&a.id), &e.game, &e.store, &e.index, "1.21.1", Loader::Fabric, &|_, _, _| {})
            .unwrap();
    assert!(r.check.issues.is_empty(), "{:?}", r.check);
    assert!(e.game.join("mods/iris-1.10.9.jar").is_file() && e.game.join("mods/sodium-0.8.9.jar").is_file());
}
