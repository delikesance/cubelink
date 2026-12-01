use super::*;
use crate::mod_meta::tests::zip_bytes;
use crate::providers::curseforge_api::CfApi;
use crate::providers::modrinth_api::ModrinthClient;
use serde_json::json;
use sha2::{Digest, Sha512};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn providers(mr: &MockServer, cf: &MockServer) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base(cf.uri(), "k"),
        allow_loopback: true,
    }
}

struct Env {
    _d: tempfile::TempDir,
    store: PathBuf,
    index: StoreIndex,
    game: PathBuf,
}

fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(store.join("index.sqlite")).unwrap();
    let game = d.path().join("inst").join("minecraft");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    Env { _d: d, store, index, game }
}

fn dlo() -> DlOptions {
    DlOptions { attempts: 1, ..Default::default() }
}

fn fab(id: &str, version: &str, extra: &str) -> Vec<u8> {
    format!(r#"{{"id":"{id}","version":"{version}","name":"{}"{extra}}}"#, id.to_uppercase()).into_bytes()
}

fn fabjar(id: &str, version: &str, extra: &str) -> Vec<u8> {
    zip_bytes(&[("fabric.mod.json", &fab(id, version, extra))])
}

fn put(e: &Env, name: &str, bytes: &[u8]) {
    std::fs::write(e.game.join("mods").join(name), bytes).unwrap();
}

fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

fn mr_version(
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

async fn serve(s: &MockServer, p: &str, body: &[u8]) {
    Mock::given(method("GET"))
        .and(path(p.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .mount(s)
        .await;
}

async fn project_versions(s: &MockServer, project: &str, versions: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{project}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(versions))
        .mount(s)
        .await;
}

async fn known_hashes(s: &MockServer, entries: serde_json::Value) {
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries))
        .mount(s)
        .await;
}

async fn no_cf_fingerprints(s: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints/432"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"exactMatches": []}})))
        .mount(s)
        .await;
}

fn sha1_of(e: &Env, name: &str) -> String {
    crate::mojang::versions::sha1_hex(&std::fs::read(e.game.join("mods").join(name)).unwrap())
}

async fn run_plan(e: &Env, mr: &MockServer, cf: &MockServer) -> PreparedFix {
    plan(&providers(mr, cf), "1.21.1", Loader::Fabric, &e.game, &e.store, &e.index, &dlo(), &|_, _, _| {})
        .await
        .unwrap()
}

fn listing(e: &Env) -> Vec<(String, u64)> {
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

async fn check_iris(e: &Env, mr: &MockServer, cf: &MockServer, only: Option<&str>) -> ContentCheck {
    check_content(
        &providers(mr, cf),
        "1.21.1",
        Loader::Fabric,
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        BrowseSource::Modrinth,
        "IRIS",
        only,
    )
    .await
    .unwrap()
}

/// Fiche Parcourir : la version proposée par défaut est la plus récente qui va avec le pack, et le mod déjà
/// présent (même sans provenance, d'après son id) est reconnu.
#[tokio::test]
async fn content_check_recommends_compatible_version_and_sees_installed() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "sodium-0.8.9.jar", &fabjar("sodium", "0.8.9", ""));
    put(&e, "iris-old.jar.disabled", &fabjar("iris", "1.9.0", r#","depends":{"sodium":"0.8.x"}"#));
    let new = fabjar("iris", "1.11.4", r#","depends":{"sodium":"0.9.x"}"#);
    let old = fabjar("iris", "1.10.9", r#","depends":{"sodium":"0.8.x"}"#);
    project_versions(
        &mr,
        "IRIS",
        json!([
            mr_version(&mr, "i2", "IRIS", "1.11.4", "iris-1.11.4.jar", &new, json!([])),
            mr_version(&mr, "i1", "IRIS", "1.10.9", "iris-1.10.9.jar", &old, json!([])),
        ]),
    )
    .await;
    serve(&mr, "/cdn/iris-1.11.4.jar", &new).await;
    serve(&mr, "/cdn/iris-1.10.9.jar", &old).await;
    let c = check_iris(&e, &mr, &cf, None).await;
    assert_eq!(c.recommended.as_deref(), Some("i1"), "{c:?}");
    assert_eq!(c.installed, vec!["iris-old.jar"]);
    assert!(!c.verdicts[0].ok && c.verdicts[0].problems[0].to_lowercase().contains("sodium"), "{c:?}");
    assert!(c.blockers.is_empty());
    // Version précise demandée : verdict de celle-là seulement.
    let c = check_iris(&e, &mr, &cf, Some("i2")).await;
    assert_eq!((c.verdicts.len(), c.verdicts[0].ok, c.recommended.is_none()), (1, false, true));
}

/// Un mod déjà présent incompatible avec toutes les versions : aucune recommandée, blocage expliqué.
#[tokio::test]
async fn content_check_reports_blockers() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "embeddium.jar", &fabjar("embeddium", "1.0", ""));
    let iris = fabjar("iris", "1.11.4", r#","breaks":{"embeddium":"*"}"#);
    project_versions(
        &mr,
        "IRIS",
        json!([mr_version(&mr, "i2", "IRIS", "1.11.4", "iris-1.11.4.jar", &iris, json!([]))]),
    )
    .await;
    serve(&mr, "/cdn/iris-1.11.4.jar", &iris).await;
    let c = check_iris(&e, &mr, &cf, None).await;
    assert!(c.recommended.is_none() && c.installed.is_empty(), "{c:?}");
    assert_eq!(c.blockers.len(), 1, "{c:?}");
    assert!(c.blockers[0].contains("EMBEDDIUM"), "{c:?}");
}

/// Une mise à jour du fournisseur qui casserait un autre mod du pack est écartée (simulation dans le pack).
#[tokio::test]
async fn provider_update_that_breaks_another_mod_is_refused() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    let a_new = fabjar("a", "2.0", r#","depends":{"flywheel":">=1.0"}"#);
    put(&e, "a-2.0.jar", &a_new);
    put(&e, "b.jar", &fabjar("b", "1.0", r#","depends":{"flywheel":"<1.0"}"#));
    put(&e, "fly-0.9.jar", &fabjar("flywheel", "0.9", ""));
    mods::record_provenance(
        &e.game,
        &[
            ("a-2.0.jar".into(), Provenance { source: "modrinth".into(), id: "AAA".into() }),
            ("fly-0.9.jar".into(), Provenance { source: "modrinth".into(), id: "FLY".into() }),
        ],
    )
    .unwrap();
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    let fly_new = fabjar("flywheel", "1.2", "");
    project_versions(&mr, "FLY", json!([mr_version(&mr, "f2", "FLY", "1.2", "fly-1.2.jar", &fly_new, json!([]))]))
        .await;
    serve(&mr, "/cdn/fly-1.2.jar", &fly_new).await;
    let a_old = fabjar("a", "1.5", r#","depends":{"flywheel":">=0.9"}"#);
    project_versions(
        &mr,
        "AAA",
        json!([
            mr_version(&mr, "a2", "AAA", "2.0", "a-2.0.jar", &a_new, json!([])),
            mr_version(&mr, "a1", "AAA", "1.5", "a-1.5.jar", &a_old, json!([])),
        ]),
    )
    .await;
    serve(&mr, "/cdn/a-1.5.jar", &a_old).await;
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    assert_eq!(p.plan.actions[0].title, "Revenir à A 1.5 (Modrinth)");
    let r = apply(
        &p,
        &[p.plan.actions[0].id.clone()],
        &e.game,
        &e.store,
        &e.index,
        "1.21.1",
        Loader::Fabric,
        &|_, _, _| {},
    )
    .unwrap();
    assert!(r.check.issues.is_empty(), "{:?}", r.check);
}

#[tokio::test]
async fn disables_older_duplicate_without_network() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a-new.jar", &fabjar("same", "2.0", ""));
    put(&e, "a-old.jar", &fabjar("same", "1.0", ""));
    let before = listing(&e);
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    let a = &p.plan.actions[0];
    // `a-new.jar` vient avant `a-old.jar` par ordre de nom : la référence de `check` est la plus récente ici.
    assert_eq!(
        (a.kind.as_str(), a.file.as_deref(), a.title.as_str()),
        ("disable", Some("a-old.jar"), "Désactiver l'ancien exemplaire de SAME")
    );
    assert!(mr.received_requests().await.unwrap().is_empty() && cf.received_requests().await.unwrap().is_empty());
    let r =
        apply(&p, std::slice::from_ref(&a.id), &e.game, &e.store, &e.index, "1.21.1", Loader::Fabric, &|_, _, _| {})
            .unwrap();
    assert!(r.check.issues.is_empty());
    assert!(e.game.join("mods/a-old.jar.disabled").is_file());
    undo(&e.game, &r.backup_id.unwrap(), &e.index, "1.21.1", Loader::Fabric).unwrap();
    assert_eq!(listing(&e), before);
}

#[tokio::test]
async fn incompatible_is_never_automatic() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","breaks":{"b":"*"}"#));
    put(&e, "b.jar", &fabjar("b", "1.0", ""));
    let p = run_plan(&e, &mr, &cf).await;
    assert!(p.plan.actions.is_empty());
    assert_eq!(p.plan.unresolved.len(), 1);
    assert_eq!(p.plan.unresolved[0].reason, "Incompatibilité : choisis toi-même le mod à désactiver.");
}

#[tokio::test]
async fn curseforge_non_distributable_is_unresolved_with_page() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"closed-lib":"*"}"#));
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 5, "name": "Closed", "slug": "closed-lib"}], "pagination": {"totalCount": 1}})))
        .mount(&cf)
        .await;
    Mock::given(method("GET")).and(path("/v1/mods/5/files")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 50, "modId": 5, "fileName": "closed.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.21.1", "Fabric"]}]}))).mount(&cf).await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/5"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data": {"id": 5, "name": "Closed", "slug": "closed-lib",
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/closed-lib"}}})),
        )
        .mount(&cf)
        .await;
    let p = run_plan(&e, &mr, &cf).await;
    assert!(p.plan.actions.is_empty(), "{:?}", p.plan);
    let u = &p.plan.unresolved[0];
    assert_eq!(u.reason, "L'auteur interdit le téléchargement par les applications (CurseForge).");
    assert_eq!(u.page_url.as_deref(), Some("https://www.curseforge.com/minecraft/mc-mods/closed-lib"));
}

#[tokio::test]
async fn installs_from_curseforge_when_modrinth_has_nothing() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a.jar", &fabjar("a", "1.0", r#","depends":{"lib-y":"*"}"#));
    known_hashes(&mr, json!({})).await;
    no_cf_fingerprints(&cf).await;
    let lib = fabjar("lib-y", "3.0", "");
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": 7, "name": "Y", "slug": "lib-y"}]})),
        )
        .mount(&cf)
        .await;
    Mock::given(method("GET")).and(path("/v1/mods/7/files")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 70, "modId": 7, "displayName": "Lib Y 3.0", "fileName": "lib-y.jar", "fileDate": "2024-01-01T00:00:00Z", "fileLength": lib.len(),
             "downloadUrl": format!("{}/dl/lib-y.jar", cf.uri()), "gameVersions": ["1.21.1", "Fabric"], "hashes": []}]}))).mount(&cf).await;
    serve(&cf, "/dl/lib-y.jar", &lib).await;
    let p = run_plan(&e, &mr, &cf).await;
    assert_eq!(p.plan.actions.len(), 1, "{:?}", p.plan);
    assert_eq!(
        (p.plan.actions[0].title.as_str(), p.plan.actions[0].source.as_deref()),
        ("Installer LIB-Y 3.0 (CurseForge)", Some("curseforge"))
    );
    let r = apply(
        &p,
        &[p.plan.actions[0].id.clone()],
        &e.game,
        &e.store,
        &e.index,
        "1.21.1",
        Loader::Fabric,
        &|_, _, _| {},
    )
    .unwrap();
    assert!(r.check.issues.is_empty(), "{:?}", r.check);
    assert_eq!(mods::read_provenance(&e.game)["lib-y.jar"], Provenance { source: "curseforge".into(), id: "7".into() });
}

#[tokio::test]
async fn partial_apply_failure_and_empty_backup() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    put(&e, "a-new.jar", &fabjar("same", "2.0", ""));
    put(&e, "a-old.jar", &fabjar("same", "1.0", ""));
    let p = run_plan(&e, &mr, &cf).await;
    // Le fichier disparaît entre le plan et l'application : l'action échoue, rien n'est sauvegardé.
    std::fs::remove_file(e.game.join("mods/a-old.jar")).unwrap();
    let r = apply(
        &p,
        &[p.plan.actions[0].id.clone()],
        &e.game,
        &e.store,
        &e.index,
        "1.21.1",
        Loader::Fabric,
        &|_, _, _| {},
    )
    .unwrap();
    assert_eq!((r.applied.len(), r.failed.len()), (0, 1));
    assert!(r.backup_id.is_none());
    assert!(
        !e.game.join("mods").join(BACKUP_DIR).exists()
            || std::fs::read_dir(e.game.join("mods").join(BACKUP_DIR)).unwrap().count() == 0
    );
}

#[test]
fn fingerprint_changes_with_mods_and_ignores_backups() {
    let e = env();
    put(&e, "a.jar", b"1");
    let f1 = mods_fingerprint(&e.game);
    assert_eq!(f1, mods_fingerprint(&e.game));
    std::fs::create_dir_all(e.game.join("mods").join(BACKUP_DIR).join("x")).unwrap();
    assert_eq!(f1, mods_fingerprint(&e.game));
    put(&e, "b.jar", b"2");
    assert_ne!(f1, mods_fingerprint(&e.game));
}

#[test]
fn keeps_only_five_backups_and_validates_ids() {
    let e = env();
    for i in 0..8 {
        let d = backup_root(&e.game).join(format!("{i:03}"));
        write_manifest(&d, &Manifest { id: format!("{i:03}"), ..Default::default() }).unwrap();
    }
    prune_backups(&e.game);
    let left: Vec<String> = std::fs::read_dir(backup_root(&e.game))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(left.len(), 5);
    assert!(!left.contains(&"000".to_string()) && left.contains(&"007".to_string()));
    assert!(undo(&e.game, "../x", &e.index, "1.21.1", Loader::Fabric).is_err());
    assert!(matches!(undo(&e.game, "nope", &e.index, "1.21.1", Loader::Fabric), Err(Error::NotFound(_))));
}

/// Réseau réel, copie TEMPORAIRE d'un pack (jamais d'écriture dans APPDATA) : Fabric API retirée, le plan doit
/// proposer de l'installer. `cargo test -p cubelink-core --lib -- --ignored --nocapture plan_reel_fabric_api_retiree`.
#[tokio::test]
#[ignore = "réseau réel"]
async fn plan_reel_fabric_api_retiree() {
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let src = PathBuf::from(appdata).join("app.cubelink.launcher").join("instances").join("fabulously-optimized");
    let inst: crate::types::Instance =
        serde_json::from_str(&std::fs::read_to_string(src.join("instance.json")).unwrap()).unwrap();
    let e = env();
    let mut removed = Vec::new();
    for m in mods::list(&src.join("minecraft")).unwrap() {
        let from = src.join("minecraft/mods").join(&m.file);
        let is_api = m.enabled && jar_meta(&from).is_some_and(|meta| meta.mods.iter().any(|x| x.id == "fabric-api"));
        if is_api {
            removed.push(m.file);
            continue;
        }
        std::fs::copy(&from, e.game.join("mods").join(&m.file)).unwrap();
    }
    println!("== {} ({} {:?}) : retiré {:?}", inst.name, inst.minecraft, inst.loader.loader, removed);
    assert!(!removed.is_empty(), "Fabric API absente de l'instance d'origine");
    let p = Providers { modrinth: ModrinthClient::new("cubelink-test"), cf: CfApi::new(), allow_loopback: false };
    let t = std::time::Instant::now();
    let prep = plan(&p, &inst.minecraft, inst.loader.loader, &e.game, &e.store, &e.index, &dlo(), &|d, t, l| {
        println!("   [{d}/{t}] {l}")
    })
    .await
    .unwrap();
    println!("plan en {:?}", t.elapsed());
    for a in &prep.plan.actions {
        println!("ACTION {} [{}] {} | {:?} | {:?}", a.id, a.kind, a.title, a.detail, a.issue_files);
    }
    for u in &prep.plan.unresolved {
        println!("NON RESOLU {} ({}) : {} -> {} {:?}", u.mod_name, u.file, u.message, u.reason, u.page_url);
    }
    assert!(
        prep.plan.actions.iter().any(|a| a.kind == "install" && a.title.starts_with("Installer Fabric API")),
        "{:?}",
        prep.plan
    );
    let ids: Vec<String> = prep.plan.actions.iter().map(|a| a.id.clone()).collect();
    let r =
        apply(&prep, &ids, &e.game, &e.store, &e.index, &inst.minecraft, inst.loader.loader, &|_, _, _| {}).unwrap();
    println!("appliqué : {:?} ; échecs : {:?} ; problèmes restants : {}", r.applied, r.failed, r.check.issues.len());
    for i in &r.check.issues {
        println!("   [{}] {} : {}", i.kind, i.mod_name, i.message);
    }
}

/// Réseau réel sur une copie TEMPORAIRE de l'instance `CUBELINK_FIX_INSTANCE` (dossier sous APPDATA, jamais modifié) :
/// imprime le plan puis l'applique à la copie.
/// `CUBELINK_FIX_INSTANCE=trop-styl cargo test -p cubelink-core --lib -- --ignored --nocapture plan_reel_instance`.
#[tokio::test]
#[ignore = "réseau réel"]
async fn plan_reel_instance() {
    let (Some(appdata), Ok(name)) = (std::env::var_os("APPDATA"), std::env::var("CUBELINK_FIX_INSTANCE")) else {
        return;
    };
    let src = PathBuf::from(appdata).join("app.cubelink.launcher").join("instances").join(name);
    let inst: crate::types::Instance =
        serde_json::from_str(&std::fs::read_to_string(src.join("instance.json")).unwrap()).unwrap();
    let e = env();
    for m in mods::list(&src.join("minecraft")).unwrap() {
        std::fs::copy(src.join("minecraft/mods").join(&m.file), e.game.join("mods").join(&m.file)).unwrap();
    }
    let before = mod_check::check(&e.game, &inst.minecraft, loader_str(inst.loader.loader)).unwrap();
    println!(
        "== {} ({} {:?}) : {} problème(s) au départ",
        inst.name,
        inst.minecraft,
        inst.loader.loader,
        before.issues.len()
    );
    for i in &before.issues {
        println!("   [{}] {} : {}", i.kind, i.mod_name, i.message);
    }
    let p = Providers { modrinth: ModrinthClient::new("cubelink-test"), cf: CfApi::new(), allow_loopback: false };
    let t = std::time::Instant::now();
    let prep = plan(&p, &inst.minecraft, inst.loader.loader, &e.game, &e.store, &e.index, &dlo(), &|d, t, l| {
        println!("   [{d}/{t}] {l}")
    })
    .await
    .unwrap();
    println!("plan en {:?}", t.elapsed());
    for a in &prep.plan.actions {
        println!("ACTION {} [{}] {} | {:?}", a.id, a.kind, a.title, a.detail);
    }
    for u in &prep.plan.unresolved {
        println!("NON RESOLU {} ({}) : {} -> {}", u.mod_name, u.file, u.message, u.reason);
    }
    let ids: Vec<String> = prep.plan.actions.iter().map(|a| a.id.clone()).collect();
    let r =
        apply(&prep, &ids, &e.game, &e.store, &e.index, &inst.minecraft, inst.loader.loader, &|_, _, _| {}).unwrap();
    println!("appliqué : {:?} ; échecs : {:?} ; problèmes restants : {}", r.applied, r.failed, r.check.issues.len());
    for i in &r.check.issues {
        println!("   [{}] {} : {}", i.kind, i.mod_name, i.message);
    }
}

// ---------- Installation depuis le catalogue : même mod sous un autre nom (#50) ----------

fn inst_fabric() -> crate::types::Instance {
    crate::types::Instance {
        id: "i1".into(),
        name: "t".into(),
        minecraft: "1.21.1".into(),
        loader: crate::types::LoaderSpec { loader: Loader::Fabric, version: "1".into() },
        ram_mb: 2048,
        mod_count: 0,
        java_path: None,
        jvm_args: String::new(),
        wrapper: String::new(),
        art: None,
        pack: None,
    }
}

fn browse_input(id: &str) -> browse::BrowseInstallInput {
    browse::BrowseInstallInput {
        source: BrowseSource::Modrinth,
        id: id.into(),
        kind: BrowseKind::Mod,
        version_id: None,
        instance_id: Some("i1".into()),
        ram_mb: None,
    }
}

async fn mount_project(mr: &MockServer, project: &str, number: &str, file: &str, body: &[u8], deps: serde_json::Value) {
    let v = mr_version(mr, &format!("v-{number}"), project, number, file, body, deps);
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{project}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(mr)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/cdn/{file}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .mount(mr)
        .await;
}

async fn install(
    mr: &MockServer,
    cf: &MockServer,
    e: &Env,
    project: &str,
) -> crate::types::Result<browse::InstallReport> {
    browse::install_content(
        &providers(mr, cf),
        &browse_input(project),
        &inst_fabric(),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
}

fn mod_files(e: &Env) -> Vec<String> {
    mods::list(&e.game).unwrap().into_iter().map(|m| m.file).collect()
}

fn backups(e: &Env) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(backup_root(&e.game))
        .map(|rd| rd.flatten().map(|x| x.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Le cas du ticket : un jar du même mod sans provenance (modpack, ajout manuel) ne doit pas rester à côté du nouveau.
#[tokio::test]
async fn install_replaces_same_mod_without_provenance() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let new_jar = fabjar("sodium", "0.5.11", "");
    mount_project(&mr, "SOD", "0.5.11", "sodium-fabric-0.5.11.jar", &new_jar, json!([])).await;
    let e = env();
    let old = fabjar("sodium", "0.5.8", "");
    let other = fabjar("lithium", "0.12.0", "");
    put(&e, "sodium-fabric-0.5.8.jar", &old);
    put(&e, "lithium.jar", &other);
    // Sans le correctif, la vérification annonçait déjà ce remplacement.
    let c = check_content(
        &providers(&mr, &cf),
        "1.21.1",
        Loader::Fabric,
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        BrowseSource::Modrinth,
        "SOD",
        None,
    )
    .await
    .unwrap();
    assert_eq!(c.installed, vec!["sodium-fabric-0.5.8.jar".to_string()]);

    let r = install(&mr, &cf, &e, "SOD").await.unwrap();
    assert_eq!(r.installed, vec!["sodium-fabric-0.5.11.jar".to_string()]);
    assert_eq!(r.replaced, vec!["sodium-fabric-0.5.8.jar".to_string()]);
    assert_eq!(mod_files(&e), vec!["lithium.jar".to_string(), "sodium-fabric-0.5.11.jar".to_string()]);
    assert_eq!(mods::read_provenance(&e.game)["sodium-fabric-0.5.11.jar"].id, "SOD");
    assert!(mod_check::check(&e.game, "1.21.1", "fabric").unwrap().issues.iter().all(|i| i.kind != "duplicate"));

    // L'ancien jar est dans une sauvegarde annulable.
    let b = backups(&e);
    assert_eq!(b.len(), 1);
    assert_eq!(std::fs::read(backup_root(&e.game).join(&b[0]).join("sodium-fabric-0.5.8.jar")).unwrap(), old);
    assert_eq!(std::fs::read(e.game.join("mods/lithium.jar")).unwrap(), other);
    undo(&e.game, &b[0], &e.index, "1.21.1", Loader::Fabric).unwrap();
    assert_eq!(mod_files(&e), vec!["lithium.jar".to_string(), "sodium-fabric-0.5.8.jar".to_string()]);
    assert!(backups(&e).is_empty());
}

/// Le doublon désactivé (`.jar.disabled`) est aussi mis de côté, et sa provenance éventuelle d'un autre projet suit.
#[tokio::test]
async fn install_backs_up_disabled_and_foreign_provenance_duplicates() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    mount_project(&mr, "SOD", "0.5.11", "sodium-fabric-0.5.11.jar", &fabjar("sodium", "0.5.11", ""), json!([])).await;
    let e = env();
    put(&e, "sodium-old.jar.disabled", &fabjar("sodium", "0.5.0", ""));
    put(&e, "sodium-cf.jar", &fabjar("sodium", "0.5.8", ""));
    mods::record_provenance(
        &e.game,
        &[("sodium-cf.jar".into(), Provenance { source: "curseforge".into(), id: "394468".into() })],
    )
    .unwrap();
    let r = install(&mr, &cf, &e, "SOD").await.unwrap();
    assert_eq!(r.replaced.len(), 2);
    assert_eq!(mod_files(&e), vec!["sodium-fabric-0.5.11.jar".to_string()]);
    assert!(!mods::read_provenance(&e.game).contains_key("sodium-cf.jar"));
    // Annuler remet les deux fichiers, avec la provenance.
    undo(&e.game, &backups(&e)[0], &e.index, "1.21.1", Loader::Fabric).unwrap();
    assert_eq!(mod_files(&e), vec!["sodium-cf.jar".to_string(), "sodium-old.jar.disabled".to_string()]);
    assert_eq!(mods::read_provenance(&e.game)["sodium-cf.jar"].id, "394468");
}

/// Mise à jour ordinaire (même projet, même provenance) : comportement inchangé, pas de sauvegarde.
#[tokio::test]
async fn install_update_same_project_keeps_old_behaviour() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    mount_project(&mr, "SOD", "0.5.11", "sodium-fabric-0.5.11.jar", &fabjar("sodium", "0.5.11", ""), json!([])).await;
    let e = env();
    put(&e, "sodium-fabric-0.5.8.jar", &fabjar("sodium", "0.5.8", ""));
    mods::record_provenance(
        &e.game,
        &[("sodium-fabric-0.5.8.jar".into(), Provenance { source: "modrinth".into(), id: "SOD".into() })],
    )
    .unwrap();
    let r = install(&mr, &cf, &e, "SOD").await.unwrap();
    assert!(r.replaced.is_empty());
    assert_eq!(mod_files(&e), vec!["sodium-fabric-0.5.11.jar".to_string()]);
    assert!(backups(&e).is_empty());
}

/// Un jar d'un autre mod, ou illisible, n'est jamais touché ; le garde-fou « même nom qu'un ajout manuel » reste.
#[tokio::test]
async fn install_never_touches_other_or_unreadable_jars() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    mount_project(&mr, "SOD", "0.5.11", "sodium-fabric-0.5.11.jar", &fabjar("sodium", "0.5.11", ""), json!([])).await;
    let e = env();
    put(&e, "lithium.jar", &fabjar("lithium", "1", ""));
    put(&e, "cassé.jar", b"pas un zip");
    let r = install(&mr, &cf, &e, "SOD").await.unwrap();
    assert!(r.replaced.is_empty() && backups(&e).is_empty());
    assert_eq!(mod_files(&e).len(), 3);

    let e2 = env();
    put(&e2, "sodium-fabric-0.5.11.jar", &fabjar("sodium", "0.5.8", ""));
    mods::record_provenance(
        &e2.game,
        &[("sodium-fabric-0.5.11.jar".into(), Provenance { source: "custom".into(), id: String::new() })],
    )
    .unwrap();
    assert!(install(&mr, &cf, &e2, "SOD").await.is_err());
    assert_eq!(mod_files(&e2), vec!["sodium-fabric-0.5.11.jar".to_string()]);
}

/// Une dépendance obligatoire déjà fournie sous un autre nom n'est ni téléchargée dans `mods/` ni dupliquée.
#[tokio::test]
async fn install_skips_dependency_already_present_under_another_name() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let deps = json!([{"project_id": "API", "version_id": null, "dependency_type": "required"}]);
    mount_project(&mr, "IRIS", "1.7", "iris-1.7.jar", &fabjar("iris", "1.7", ""), deps).await;
    mount_project(&mr, "API", "0.100", "fabric-api-0.100.jar", &fabjar("fabric-api", "0.100", ""), json!([])).await;
    let e = env();
    let api = fabjar("fabric-api", "0.99", "");
    put(&e, "fabric-api-pack.jar", &api);
    let r = install(&mr, &cf, &e, "IRIS").await.unwrap();
    assert_eq!(r.installed, vec!["iris-1.7.jar".to_string()]);
    assert!(r.replaced.is_empty());
    assert_eq!(mod_files(&e), vec!["fabric-api-pack.jar".to_string(), "iris-1.7.jar".to_string()]);
    assert_eq!(std::fs::read(e.game.join("mods/fabric-api-pack.jar")).unwrap(), api);
}

/// Une dépendance seulement présente sous un autre nom *désactivé* n'est pas fournie : elle est installée.
#[tokio::test]
async fn install_adds_dependency_when_other_name_is_disabled() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let deps = json!([{"project_id": "API", "version_id": null, "dependency_type": "required"}]);
    mount_project(&mr, "IRIS", "1.7", "iris-1.7.jar", &fabjar("iris", "1.7", ""), deps).await;
    mount_project(&mr, "API", "0.100", "fabric-api-0.100.jar", &fabjar("fabric-api", "0.100", ""), json!([])).await;
    let e = env();
    put(&e, "fabric-api-old.jar.disabled", &fabjar("fabric-api", "0.99", ""));
    let r = install(&mr, &cf, &e, "IRIS").await.unwrap();
    assert!(r.installed.contains(&"fabric-api-0.100.jar".to_string()), "{r:?}");
    // L'ancien jar désactivé est mis de côté (réversible), pas laissé à côté du nouveau.
    assert_eq!(r.replaced, vec!["fabric-api-old.jar.disabled".to_string()]);
    assert_eq!(backups(&e).len(), 1);
}

/// Si la pose du nouveau jar échoue, l'ancien revient à sa place avec sa provenance et aucune sauvegarde ne reste.
#[tokio::test]
async fn install_failure_restores_replaced_jars() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    mount_project(&mr, "SOD", "0.5.11", "sodium-fabric-0.5.11.jar", &fabjar("sodium", "0.5.11", ""), json!([])).await;
    let e = env();
    put(&e, "sodium-fabric-0.5.8.jar", &fabjar("sodium", "0.5.8", ""));
    mods::record_provenance(
        &e.game,
        &[("sodium-fabric-0.5.8.jar".into(), Provenance { source: "curseforge".into(), id: "9".into() })],
    )
    .unwrap();
    // La destination est un dossier non vide : la pose échoue.
    std::fs::create_dir_all(e.game.join("mods/sodium-fabric-0.5.11.jar")).unwrap();
    std::fs::write(e.game.join("mods/sodium-fabric-0.5.11.jar/x"), b"x").unwrap();
    assert!(install(&mr, &cf, &e, "SOD").await.is_err());
    assert!(e.game.join("mods/sodium-fabric-0.5.8.jar").is_file());
    assert_eq!(mods::read_provenance(&e.game)["sodium-fabric-0.5.8.jar"].id, "9");
    assert!(backups(&e).is_empty());
}

/// Réseau réel : compatibilité du projet Modrinth `CUBELINK_CHECK_PROJECT` avec l'instance `CUBELINK_FIX_INSTANCE`
/// (lecture seule de l'instance ; les jars candidats vont dans un magasin temporaire).
#[tokio::test]
#[ignore = "réseau réel"]
async fn content_check_reel() {
    let (Some(appdata), Ok(name), Ok(project)) =
        (std::env::var_os("APPDATA"), std::env::var("CUBELINK_FIX_INSTANCE"), std::env::var("CUBELINK_CHECK_PROJECT"))
    else {
        return;
    };
    let src = PathBuf::from(appdata).join("app.cubelink.launcher").join("instances").join(name);
    let inst: crate::types::Instance =
        serde_json::from_str(&std::fs::read_to_string(src.join("instance.json")).unwrap()).unwrap();
    let e = env();
    let p = Providers { modrinth: ModrinthClient::new("cubelink-test"), cf: CfApi::new(), allow_loopback: false };
    let t = std::time::Instant::now();
    let c = check_content(
        &p,
        &inst.minecraft,
        inst.loader.loader,
        &src.join("minecraft"),
        &e.store,
        &e.index,
        &dlo(),
        BrowseSource::Modrinth,
        &project,
        None,
    )
    .await
    .unwrap();
    println!("en {:?} : {c:#?}", t.elapsed());
}
