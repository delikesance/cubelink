//! Tests de la recherche de modpack.

use super::lookup::{lookup_and_apply, lookup_modpack, pick_best};
use super::tests::{modrinth_project, providers, store};
use super::*;
use crate::types::PackOrigin;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn lookup_exact_match_then_none() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
            {"project_id": "A", "slug": "a", "title": "Mon Pack Deluxe Edition", "author": "x"},
            {"project_id": "B", "slug": "b", "title": "mon-pack", "author": "x"}], "total_hits": 2})))
        .mount(&mr)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
        .mount(&cf)
        .await;
    let p = providers(&mr, &cf, true);
    assert_eq!(lookup_modpack(&p, "Mon Pack", false).await.unwrap(), (BrowseSource::Modrinth, "B".to_string()));
    // Contenant : « Mon Pack Deluxe Edition » contient « Mon Pack Deluxe ».
    assert_eq!(lookup_modpack(&p, "Mon Pack Deluxe", false).await.unwrap(), (BrowseSource::Modrinth, "A".to_string()));
    match lookup_modpack(&p, "Totalement Autre", false).await.unwrap_err() {
        Error::NotFound(m) => {
            assert_eq!(m, "Aucun modpack correspondant à « Totalement Autre » trouvé. Choisis une image à la main.")
        }
        e => panic!("{e:?}"),
    }
}

#[tokio::test]
async fn lookup_falls_back_to_curseforge_and_applies() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [], "total_hits": 0})))
        .mount(&mr)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": 7, "name": "Mon Pack"}]})))
        .mount(&cf)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/7"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data": {"id": 7, "name": "Mon Pack", "summary": "s"}})),
        )
        .mount(&cf)
        .await;
    let (_t, s, i) = store();
    let u = lookup_and_apply(&providers(&mr, &cf, true), &s, &i.id, false).await.unwrap();
    let a = u.art.unwrap();
    assert_eq!((a.source.as_str(), a.project_id.as_str()), ("curseforge", "7"));
}

#[tokio::test]
async fn lookup_uses_exact_pack_project_without_name_search() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    // La recherche par nom désignerait un homonyme (« Mon Pack » -> HOMONYME) : elle ne doit pas être appelée.
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
            {"project_id": "HOMONYME", "slug": "h", "title": "Mon Pack", "author": "x"}], "total_hits": 1})))
        .expect(0)
        .mount(&mr)
        .await;
    modrinth_project(&mr, "VRAI", json!({"id": "VRAI", "title": "Le vrai pack"})).await;
    let (_t, s, i) = store();
    s.set_pack(
        &i.id,
        Some(PackOrigin { source: "modrinth".into(), project_id: "VRAI".into(), version_id: "V1".into() }),
    )
    .unwrap();
    for auto in [true, false] {
        let u = lookup_and_apply(&providers(&mr, &cf, true), &s, &i.id, auto).await.unwrap();
        let a = u.art.unwrap();
        assert_eq!((a.source.as_str(), a.project_id.as_str(), a.title.as_str()), ("modrinth", "VRAI", "Le vrai pack"));
        // apply_art relit puis réécrit instance.json : l'origine reste.
        assert_eq!(u.pack.unwrap().version_id, "V1");
    }
}

#[tokio::test]
async fn lookup_with_pack_does_not_fall_back_to_name_on_network_error() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET")).and(path("/v2/project/VRAI")).respond_with(ResponseTemplate::new(500)).mount(&mr).await;
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
        {"project_id": "HOMONYME", "slug": "h", "title": "Mon Pack", "author": "x"}], "total_hits": 1})))
        .expect(0)
        .mount(&mr)
        .await;
    let (_t, s, i) = store();
    s.set_pack(
        &i.id,
        Some(PackOrigin { source: "modrinth".into(), project_id: "VRAI".into(), version_id: "V1".into() }),
    )
    .unwrap();
    assert!(lookup_and_apply(&providers(&mr, &cf, true), &s, &i.id, false).await.is_err());
    assert_eq!(s.get(&i.id).unwrap().art, None);
}

#[tokio::test]
async fn lookup_without_pack_keeps_name_search() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
            {"project_id": "B", "slug": "b", "title": "Mon Pack", "author": "x"}], "total_hits": 1})))
        .expect(1)
        .mount(&mr)
        .await;
    modrinth_project(&mr, "B", json!({"id": "B", "title": "Mon Pack"})).await;
    let (_t, s, i) = store();
    let a = lookup_and_apply(&providers(&mr, &cf, true), &s, &i.id, true).await.unwrap().art.unwrap();
    assert_eq!(a.project_id, "B");
}

#[test]
fn pick_best_prefere_le_bon_numero_de_version() {
    let c: Vec<(String, String)> = [
        ("Cobblemon SMP - The #1 Legendary Pokemon Adventure", "1"),
        ("All the Mods 10: To the Sky   ATM10SKY", "2"),
        ("All the Mods 10 - ATM10", "3"),
        ("All the Mods 11 - ATM11", "4"),
        ("All the Mods 11 Lite", "5"),
    ]
    .iter()
    .map(|(t, i)| (t.to_string(), i.to_string()))
    .collect();
    assert_eq!(pick_best("All the Mods 11", &c, false).as_deref(), Some("4"));
    assert_eq!(pick_best("All the Mods 12", &c, false), None);
    assert_eq!(pick_best("ab", &c, false), None);
    // Recherche automatique : nom identique seulement (« Test » ≠ « Testro's Minecraft Overhaul »).
    let t = vec![("Testro's Minecraft Overhaul".to_string(), "T".to_string())];
    assert_eq!(pick_best("Test", &t, false).as_deref(), Some("T"));
    assert_eq!(pick_best("Test", &t, true), None);
    assert_eq!(pick_best("testro's minecraft overhaul", &t, true).as_deref(), Some("T"));
}
