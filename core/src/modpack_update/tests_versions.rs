//! Tests de la liste des versions d'un modpack installé (menu « Version du modpack »).
use super::tests::{installed_inst, providers, serve_versions, ver};
use super::tests_cf::{cf_file, cf_providers, installed, mount_files};
use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn ids(list: &[ModpackVersion]) -> Vec<&str> {
    list.iter().map(|v| v.version_id.as_str()).collect()
}

#[tokio::test]
async fn modrinth_lists_every_compatible_version_newest_first_with_the_installed_one_marked() {
    let mr = MockServer::start().await;
    serve_versions(
        &mr,
        vec![
            ver("v3beta", "1.5.0-beta", "2026-05-01T00:00:00Z", "beta"),
            ver("v3", "1.4.2", "2026-04-01T00:00:00Z", "release"),
            ver("v2", "1.4.1", "2026-03-01T00:00:00Z", "release"),
            ver("v1", "1.4.0", "2026-02-01T00:00:00Z", "release"),
        ],
    )
    .await;

    let list = versions(&providers(&mr), &installed_inst("v2", "modrinth")).await.unwrap();

    assert_eq!(ids(&list), ["v3beta", "v3", "v2", "v1"], "plus anciennes et pré-versions comprises");
    assert_eq!(list.iter().filter(|v| v.installed).map(|v| v.version_id.as_str()).collect::<Vec<_>>(), ["v2"]);
    assert_eq!((list[0].channel.as_str(), list[1].channel.as_str()), ("beta", "release"));
    assert_eq!(
        (list[1].name.as_str(), list[1].version_number.as_str(), list[1].published.as_str()),
        ("Pack 1.4.2", "1.4.2", "2026-04-01T00:00:00Z")
    );
}

#[tokio::test]
async fn modrinth_skips_versions_without_file() {
    let mr = MockServer::start().await;
    let mut empty = ver("v2", "2", "2026-05-01T00:00:00Z", "release");
    empty["files"] = serde_json::json!([]);
    serve_versions(&mr, vec![empty, ver("v1", "1", "2026-04-01T00:00:00Z", "release")]).await;

    let list = versions(&providers(&mr), &installed_inst("v1", "modrinth")).await.unwrap();

    assert_eq!(ids(&list), ["v1"]);
}

#[tokio::test]
async fn modrinth_keeps_the_installed_version_when_the_filtered_list_lacks_it() {
    let mr = MockServer::start().await;
    serve_versions(&mr, vec![ver("v2", "2", "2026-05-01T00:00:00Z", "release")]).await;
    Mock::given(method("GET"))
        .and(path("/v2/version/vold"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ver("vold", "0.5", "2024-01-01T00:00:00Z", "release")))
        .mount(&mr)
        .await;

    let list = versions(&providers(&mr), &installed_inst("vold", "modrinth")).await.unwrap();

    assert_eq!(ids(&list), ["v2", "vold"]);
    assert!(list[1].installed);
}

#[tokio::test]
async fn empty_without_modpack_origin_and_error_when_offline() {
    let mr = MockServer::start().await;
    let mut none = installed_inst("v1", "modrinth");
    none.pack = None;
    assert!(versions(&providers(&mr), &none).await.unwrap().is_empty());

    let dead = Providers {
        modrinth: crate::providers::modrinth_api::ModrinthClient::with_base_url("http://127.0.0.1:1/v2", "test"),
        cf: crate::providers::curseforge_api::CfApi::with_base("http://127.0.0.1:1", ""),
        allow_loopback: true,
    };
    assert!(versions(&dead, &installed_inst("v1", "modrinth")).await.is_err());
}

#[tokio::test]
async fn curseforge_lists_compatible_client_files_with_their_channel() {
    let s = MockServer::start().await;
    mount_files(
        &s,
        vec![
            cf_file(1, "2024-01-01T00:00:00Z", 1, false, "1.21.1"),
            cf_file(2, "2024-03-01T00:00:00Z", 1, false, "1.21.1"),
            cf_file(3, "2024-04-01T00:00:00Z", 2, false, "1.21.1"),
            cf_file(4, "2024-05-01T00:00:00Z", 1, true, "1.21.1"),
            cf_file(5, "2024-06-01T00:00:00Z", 1, false, "1.20.1"),
        ],
    )
    .await;

    let list = versions(&cf_providers(&s, "k"), &installed("2")).await.unwrap();

    assert_eq!(ids(&list), ["3", "2", "1"], "ni pack serveur ni autre Minecraft");
    assert_eq!(list[0].channel, "beta");
    assert!(list[1].installed);
}

#[tokio::test]
async fn curseforge_is_empty_without_api_key_and_never_calls_the_api() {
    let s = MockServer::start().await;
    mount_files(&s, vec![cf_file(1, "2024-01-01T00:00:00Z", 1, false, "1.21.1")]).await;

    assert!(versions(&cf_providers(&s, ""), &installed("1")).await.unwrap().is_empty());
    assert!(s.received_requests().await.unwrap().is_empty());
}
