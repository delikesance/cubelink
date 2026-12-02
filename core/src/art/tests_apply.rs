//! Tests de l'application des illustrations et du nettoyage des préparations.

use super::stage::{apply_art, clean_stages_older_than, try_apply_art};
use super::tests::{modrinth_project, no_stage_left, project_with_shots, providers, serve, serve_slow, store, PNG};
use super::*;
use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn concurrent_applies_do_not_collide() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    project_with_shots(&mr, "P11", 4).await;
    serve(&mr, "/img/icon", PNG).await;
    for k in 0..4 {
        serve_slow(&mr, &format!("/img/{k}"), PNG, 100).await;
    }
    let (_t, s, i) = store();
    let p = providers(&mr, &cf, true);
    let (a, b) = tokio::join!(
        apply_art(&p, &s, &i.id, BrowseSource::Modrinth, "P11"),
        apply_art(&p, &s, &i.id, BrowseSource::Modrinth, "P11")
    );
    assert!(a.is_ok() && b.is_ok(), "{a:?} / {b:?}");
    let dir = s.art_dir(&i.id).unwrap();
    assert!(no_stage_left(&dir));
    let mut names: Vec<_> =
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec!["icon.png", "shot-1.png", "shot-2.png", "shot-3.png", "shot-4.png"]);
    assert_eq!(s.get(&i.id).unwrap().art.unwrap().screenshots.len(), 4);
}

#[test]
fn stale_stages_are_cleaned_but_recent_ones_kept() {
    let (_t, s, i) = store();
    let art_dir = s.art_dir(&i.id).unwrap();
    let (old, recent) = (art_dir.with_file_name("art.tmp-vieux"), art_dir.with_file_name("art.tmp-recent"));
    std::fs::create_dir_all(&old).unwrap();
    // Pas de `set_modified` sur un dossier (impossible sous Windows) : le seuil d'âge est un paramètre.
    std::thread::sleep(Duration::from_millis(400));
    std::fs::create_dir_all(&recent).unwrap();
    clean_stages_older_than(&art_dir, Duration::from_millis(200));
    assert!(!old.exists() && recent.exists());
}

#[tokio::test]
async fn network_failure_never_fails_install() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&mr).await;
    let (_t, s, i) = store();
    let p = providers(&mr, &cf, true);
    assert!(apply_art(&p, &s, &i.id, BrowseSource::Modrinth, "P").await.is_err());
    let out = try_apply_art(&p, &s, i.clone(), BrowseSource::Modrinth, "P").await;
    assert_eq!(out, i);
    assert!(!s.art_dir(&i.id).unwrap().exists() && no_stage_left(&s.art_dir(&i.id).unwrap()));
    assert_eq!(s.get(&i.id).unwrap().art, None);
    // Projet invalide côté CurseForge : même chose.
    let out = try_apply_art(&p, &s, i.clone(), BrowseSource::Curseforge, "pas-un-nombre").await;
    assert_eq!(out, i);
}

#[tokio::test]
async fn try_apply_updates_on_success() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    modrinth_project(&mr, "P5", json!({"id": "P5", "title": "Ok"})).await;
    let (_t, s, i) = store();
    let out = try_apply_art(&providers(&mr, &cf, true), &s, i, BrowseSource::Modrinth, "P5").await;
    assert_eq!(out.art.unwrap().title, "Ok");
}
