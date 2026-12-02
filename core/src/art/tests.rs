//! Tests des illustrations.

use super::download::{check_image_url, sniff};
use super::local_image::image_data_url;
use super::remote::hex_color;
use super::stage::{apply_art, apply_art_within, try_apply_art_within};
use super::*;
use crate::providers::curseforge_api::CfApi;
use crate::providers::modrinth_api::ModrinthClient;
use crate::types::{Loader, LoaderSpec};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(super) const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
pub(super) const JPG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

pub(super) fn providers(mr: &MockServer, cf: &MockServer, allow_loopback: bool) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base(cf.uri(), "k"),
        allow_loopback,
    }
}

pub(super) fn store() -> (tempfile::TempDir, InstanceStore, Instance) {
    let t = tempfile::tempdir().unwrap();
    let s = InstanceStore::new(t.path().join("instances"));
    let i = s.create("Mon Pack", "1.21.1", LoaderSpec { loader: Loader::Fabric, version: "0.1".into() }, 2048).unwrap();
    (t, s, i)
}

/// Aucun dossier de préparation `art.tmp*` à côté de `art/`.
pub(super) fn no_stage_left(art_dir: &Path) -> bool {
    std::fs::read_dir(art_dir.parent().unwrap())
        .unwrap()
        .flatten()
        .all(|e| !e.file_name().to_string_lossy().starts_with("art.tmp"))
}

/// Sert `body` sur `p` après `delay_ms` millisecondes.
pub(super) async fn serve_slow(s: &MockServer, p: &str, body: &[u8], delay_ms: u64) {
    Mock::given(method("GET"))
        .and(path(p.to_string()))
        .respond_with(
            ResponseTemplate::new(200).set_body_bytes(body.to_vec()).set_delay(Duration::from_millis(delay_ms)),
        )
        .mount(s)
        .await;
}

/// Projet Modrinth `id` avec une icône (`/img/icon`) et `n` captures `/img/0`…
pub(super) async fn project_with_shots(mr: &MockServer, id: &str, n: usize) {
    let gallery: Vec<_> =
        (0..n).map(|k| json!({"url": format!("{}/img/{k}", mr.uri()), "featured": false, "ordering": k})).collect();
    modrinth_project(
        mr,
        id,
        json!({"id": id, "title": "T", "icon_url": format!("{}/img/icon", mr.uri()), "gallery": gallery}),
    )
    .await;
}

pub(super) async fn serve(s: &MockServer, p: &str, body: &[u8]) {
    Mock::given(method("GET"))
        .and(path(p.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .mount(s)
        .await;
}

pub(super) async fn modrinth_project(mr: &MockServer, id: &str, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(mr)
        .await;
}

#[test]
fn sniff_and_color() {
    assert_eq!(sniff(PNG), Some(("image/png", "png")));
    assert_eq!(sniff(JPG), Some(("image/jpeg", "jpg")));
    assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 ").unwrap().1, "webp");
    assert_eq!(sniff(b"GIF89a..").unwrap().1, "gif");
    assert_eq!(sniff(b"<svg/>"), None);
    assert_eq!(hex_color(0x0A1B2C), "#0a1b2c");
    assert_eq!(hex_color(0xFF), "#0000ff");
}

#[test]
fn url_rules() {
    assert!(check_image_url("https://cdn.modrinth.com/a.png", false).is_ok());
    assert!(check_image_url("https://media.forgecdn.net/a.png", false).is_ok());
    assert!(check_image_url("http://cdn.modrinth.com/a.png", false).is_err());
    assert!(check_image_url("https://evil.example.com/a.png", false).is_err());
    assert!(check_image_url("https://u:p@cdn.modrinth.com/a.png", false).is_err());
    assert!(check_image_url("http://127.0.0.1:1/a.png", false).is_err());
    assert!(check_image_url("http://127.0.0.1:1/a.png", true).is_ok());
    assert!(check_image_url("http://evil.example.com/a.png", true).is_err());
}

#[tokio::test]
async fn modrinth_art_with_gallery_color_and_author() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    modrinth_project(
        &mr,
        "P1",
        json!({"id": "P1", "slug": "mon-pack", "title": "Mon Pack", "description": "résumé", "icon_url": format!("{}/img/icon", mr.uri()),
               "color": 0x00AABB, "gallery": [
            {"url": format!("{}/img/b", mr.uri()), "featured": false, "ordering": 1},
            {"url": format!("{}/img/a", mr.uri()), "featured": true, "ordering": 5},
            {"url": format!("{}/img/c", mr.uri()), "featured": false, "ordering": 0}]}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/v2/project/P1/members"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"role": "Member", "user": {"username": "bob"}}, {"role": "Owner", "user": {"username": "alice"}}])))
        .mount(&mr)
        .await;
    serve(&mr, "/img/icon", PNG).await;
    serve(&mr, "/img/a", JPG).await;
    serve(&mr, "/img/b", PNG).await;
    serve(&mr, "/img/c", PNG).await;
    let (_t, s, i) = store();
    let p = providers(&mr, &cf, true);
    let u = apply_art(&p, &s, &i.id, BrowseSource::Modrinth, "P1").await.unwrap();
    let a = u.art.unwrap();
    assert_eq!(
        (a.source.as_str(), a.title.as_str(), a.author.as_str(), a.summary.as_str()),
        ("modrinth", "Mon Pack", "alice", "résumé")
    );
    assert_eq!(a.color.as_deref(), Some("#00aabb"));
    assert_eq!(a.icon.as_deref(), Some("icon.png"));
    // featured d'abord, puis ordering croissant.
    assert_eq!(a.screenshots, vec!["shot-1.jpg", "shot-2.png", "shot-3.png"]);
    assert_eq!(a.page_url.as_deref(), Some("https://modrinth.com/modpack/mon-pack"));
    let dir = s.art_dir(&i.id).unwrap();
    assert!(dir.join("icon.png").is_file() && dir.join("shot-1.jpg").is_file());
    assert!(no_stage_left(&dir));
    assert_eq!(s.get(&i.id).unwrap().art.unwrap().title, "Mon Pack");
    // Le data URL est lisible et le type vient des octets.
    assert!(image_data_url(&s, &i.id, "shot-1.jpg").unwrap().starts_with("data:image/jpeg;base64,"));
    assert!(image_data_url(&s, &i.id, "icon.png").unwrap().starts_with("data:image/png;base64,"));
    // Une nouvelle récupération remplace tout le dossier.
    std::fs::write(dir.join("vieux.txt"), b"x").unwrap();
    apply_art(&p, &s, &i.id, BrowseSource::Modrinth, "P1").await.unwrap();
    assert!(!dir.join("vieux.txt").exists());
}

#[tokio::test]
async fn bad_images_are_skipped_but_art_is_kept() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let big = vec![0x89u8; 1]
        .into_iter()
        .chain(b"PNG\r\n\x1a\n".iter().copied())
        .chain(std::iter::repeat_n(0u8, (MAX_IMAGE_BYTES as usize) + 10))
        .collect::<Vec<u8>>();
    modrinth_project(
        &mr,
        "P2",
        json!({"id": "P2", "slug": "x", "title": "X", "description": "d", "icon_url": format!("{}/img/svg", mr.uri()), "color": null,
               "gallery": [
            {"url": format!("{}/img/big", mr.uri()), "featured": true, "ordering": 0},
            {"url": "https://evil.example.com/x.png", "featured": false, "ordering": 1},
            {"url": "http://cdn.modrinth.com/x.png", "featured": false, "ordering": 2},
            {"url": format!("{}/img/ok", mr.uri()), "featured": false, "ordering": 3}]}),
    )
    .await;
    serve(&mr, "/img/svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>").await;
    serve(&mr, "/img/big", &big).await;
    serve(&mr, "/img/ok", PNG).await;
    let (_t, s, i) = store();
    let a = apply_art(&providers(&mr, &cf, true), &s, &i.id, BrowseSource::Modrinth, "P2").await.unwrap().art.unwrap();
    assert_eq!(a.icon, None);
    assert_eq!(a.color, None);
    assert_eq!(a.author, "");
    assert_eq!(a.screenshots, vec!["shot-1.png"]);
    let names: Vec<_> = std::fs::read_dir(s.art_dir(&i.id).unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["shot-1.png"], "aucun résidu (tmp, image refusée)");
}

#[tokio::test]
async fn loopback_refused_without_flag() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    modrinth_project(&mr, "P3", json!({"id": "P3", "title": "T", "icon_url": format!("{}/img/i", mr.uri())})).await;
    serve(&mr, "/img/i", PNG).await;
    let (_t, s, i) = store();
    let a = apply_art(&providers(&mr, &cf, false), &s, &i.id, BrowseSource::Modrinth, "P3").await.unwrap().art.unwrap();
    assert_eq!(a.icon, None);
}

#[tokio::test]
async fn curseforge_art() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
        .and(path("/v1/mods/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {
            "id": 42, "name": "CF Pack", "summary": "sum", "slug": "cf-pack",
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/modpacks/cf-pack"},
            "authors": [{"name": "zed"}, {"name": "other"}],
            "logo": {"url": format!("{}/cdn/logo", cf.uri()), "thumbnailUrl": "https://media.forgecdn.net/t.png"},
            "screenshots": [{"url": format!("{}/cdn/s1", cf.uri())}, {"url": format!("{}/cdn/s2", cf.uri())}]}})))
        .mount(&cf)
        .await;
    serve(&cf, "/cdn/logo", PNG).await;
    serve(&cf, "/cdn/s1", JPG).await;
    serve(&cf, "/cdn/s2", PNG).await;
    let (_t, s, i) = store();
    let a =
        apply_art(&providers(&mr, &cf, true), &s, &i.id, BrowseSource::Curseforge, "42").await.unwrap().art.unwrap();
    assert_eq!(
        (a.source.as_str(), a.title.as_str(), a.author.as_str(), a.summary.as_str()),
        ("curseforge", "CF Pack", "zed", "sum")
    );
    assert_eq!(a.color, None);
    assert_eq!(a.icon.as_deref(), Some("icon.png"));
    assert_eq!(a.screenshots, vec!["shot-1.jpg", "shot-2.png"]);
    assert_eq!(a.page_url.as_deref(), Some("https://www.curseforge.com/minecraft/modpacks/cf-pack"));
}

#[tokio::test]
async fn at_most_six_screenshots() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let gallery: Vec<_> =
        (0..9).map(|n| json!({"url": format!("{}/img/{n}", mr.uri()), "featured": false, "ordering": n})).collect();
    modrinth_project(&mr, "P4", json!({"id": "P4", "title": "T", "gallery": gallery})).await;
    for n in 0..9 {
        serve(&mr, &format!("/img/{n}"), PNG).await;
    }
    let (_t, s, i) = store();
    let a = apply_art(&providers(&mr, &cf, true), &s, &i.id, BrowseSource::Modrinth, "P4").await.unwrap().art.unwrap();
    assert_eq!(a.screenshots.len(), 6);
}

#[tokio::test]
async fn modrinth_prefers_full_resolution_and_falls_back_to_reduced() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let u = mr.uri();
    modrinth_project(
        &mr,
        "P5",
        json!({"id": "P5", "title": "T", "gallery": [
            {"url": format!("{u}/img/a_350"), "raw_url": format!("{u}/img/a"), "ordering": 0},
            {"url": format!("{u}/img/b_350"), "raw_url": format!("{u}/img/b-absente"), "ordering": 1}]}),
    )
    .await;
    serve(&mr, "/img/a", JPG).await; // original de la 1re : jpeg
    serve(&mr, "/img/a_350", PNG).await;
    serve(&mr, "/img/b_350", PNG).await; // original de la 2e introuvable : version réduite
    let (_t, s, i) = store();
    let a = apply_art(&providers(&mr, &cf, true), &s, &i.id, BrowseSource::Modrinth, "P5").await.unwrap().art.unwrap();
    assert_eq!(a.screenshots, vec!["shot-1.jpg", "shot-2.png"]);
}

#[tokio::test]
async fn failed_screenshots_are_replaced_by_the_next_ones() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    project_with_shots(&mr, "P12", 8).await;
    serve(&mr, "/img/icon", PNG).await;
    // Les 2e et 5e sont absentes (404) : on en garde quand même 6, sur les 8 de la galerie.
    for k in [0, 2, 3, 5, 6, 7] {
        serve(&mr, &format!("/img/{k}"), PNG).await;
    }
    let (_t, s, i) = store();
    let a = apply_art(&providers(&mr, &cf, true), &s, &i.id, BrowseSource::Modrinth, "P12").await.unwrap().art.unwrap();
    assert_eq!(a.screenshots.len(), MAX_SCREENSHOTS);
    let on_disk = std::fs::read_dir(s.art_dir(&i.id).unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("shot-"))
        .count();
    assert_eq!(on_disk, MAX_SCREENSHOTS);
}

#[tokio::test]
async fn slow_screenshots_are_kept_partially_at_the_deadline() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    project_with_shots(&mr, "P6", 6).await;
    serve(&mr, "/img/icon", PNG).await;
    // 0 et 1 rapides ; 2, 3 et 4 lentes (au-delà de l'échéance) ; 5 rapide mais derrière dans la file.
    for k in [0, 1, 5] {
        serve(&mr, &format!("/img/{k}"), if k == 1 { JPG } else { PNG }).await;
    }
    for k in [2, 3, 4] {
        serve_slow(&mr, &format!("/img/{k}"), PNG, 5_000).await;
    }
    let (_t, s, i) = store();
    let p = providers(&mr, &cf, true);
    let t0 = std::time::Instant::now();
    let u = apply_art_within(&p, &s, &i.id, BrowseSource::Modrinth, "P6", Duration::from_millis(800)).await.unwrap();
    assert!(t0.elapsed() < Duration::from_secs(3), "l'échéance coupe les captures lentes");
    let a = u.art.unwrap();
    assert_eq!(a.icon.as_deref(), Some("icon.png"));
    // Les captures arrivées sont appliquées, dans l'ordre, numérotées sans trou.
    assert_eq!(a.screenshots, vec!["shot-1.png", "shot-2.jpg"]);
    let dir = s.art_dir(&i.id).unwrap();
    let mut names: Vec<_> =
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec!["icon.png", "shot-1.png", "shot-2.jpg"], "aucun résidu");
    assert!(no_stage_left(&dir));
    assert_eq!(s.get(&i.id).unwrap().art.unwrap().icon.as_deref(), Some("icon.png"));
}

#[tokio::test]
async fn try_apply_keeps_icon_when_screenshots_never_answer() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    project_with_shots(&mr, "P7", 3).await;
    serve(&mr, "/img/icon", PNG).await;
    for k in 0..3 {
        serve_slow(&mr, &format!("/img/{k}"), PNG, 30_000).await;
    }
    let (_t, s, i) = store();
    let out = try_apply_art_within(
        &providers(&mr, &cf, true),
        &s,
        i.clone(),
        BrowseSource::Modrinth,
        "P7",
        Duration::from_millis(600),
    )
    .await;
    let a = out.art.expect("l'art partiel est appliqué, l'instance n'est pas rendue inchangée");
    assert_eq!(a.icon.as_deref(), Some("icon.png"));
    assert!(a.screenshots.is_empty());
    assert!(no_stage_left(&s.art_dir(&i.id).unwrap()));
}

#[tokio::test]
async fn screenshots_download_in_parallel() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    project_with_shots(&mr, "P8", 6).await;
    for k in 0..6 {
        serve_slow(&mr, &format!("/img/{k}"), PNG, 300).await;
    }
    let (_t, s, i) = store();
    let t0 = std::time::Instant::now();
    let a = apply_art(&providers(&mr, &cf, true), &s, &i.id, BrowseSource::Modrinth, "P8").await.unwrap().art.unwrap();
    let took = t0.elapsed();
    assert_eq!(a.screenshots.len(), 6);
    // 6 × 300 ms en série = 1,8 s ; par paquets de 3 : environ 600 ms.
    assert!(took < Duration::from_millis(1500), "téléchargements en série ? {took:?}");
}

#[tokio::test]
async fn metadata_timeout_is_an_error_without_leftovers() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(10)))
        .mount(&mr)
        .await;
    let (_t, s, i) = store();
    let p = providers(&mr, &cf, true);
    assert!(apply_art_within(&p, &s, &i.id, BrowseSource::Modrinth, "P9", Duration::from_millis(300)).await.is_err());
    assert!(!s.art_dir(&i.id).unwrap().exists() && no_stage_left(&s.art_dir(&i.id).unwrap()));
}

#[tokio::test]
async fn dropped_future_leaves_no_stage() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    project_with_shots(&mr, "P10", 2).await;
    serve(&mr, "/img/icon", PNG).await;
    serve_slow(&mr, "/img/0", PNG, 30_000).await;
    serve_slow(&mr, "/img/1", PNG, 30_000).await;
    let (_t, s, i) = store();
    let p = providers(&mr, &cf, true);
    let dir = s.art_dir(&i.id).unwrap();
    // L'appelant abandonne le future en plein téléchargement : le garde nettoie.
    let r =
        tokio::time::timeout(Duration::from_millis(500), apply_art(&p, &s, &i.id, BrowseSource::Modrinth, "P10")).await;
    assert!(r.is_err());
    assert!(no_stage_left(&dir) && !dir.exists());
    assert_eq!(s.get(&i.id).unwrap().art, None);
}
