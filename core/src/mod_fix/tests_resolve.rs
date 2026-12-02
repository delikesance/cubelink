//! Tests de la résolution, de la vérification de contenu et de l'application partielle.

use super::tests::{
    dlo, env, fabjar, known_hashes, listing, mr_version, no_cf_fingerprints, project_versions, providers, put,
    run_plan, serve, Env,
};
use super::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
