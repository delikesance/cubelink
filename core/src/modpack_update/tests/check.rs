use super::*;

#[tokio::test]
async fn check_proposes_the_newest_release_only() {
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
    let p = providers(&mr);
    let u = check(&p, &installed_inst("v1", "modrinth")).await.unwrap().unwrap();
    assert_eq!((u.version_id.as_str(), u.version_number.as_str(), u.name.as_str()), ("v3", "1.4.2", "Pack 1.4.2"));
    // Déjà à jour (la bêta plus récente n'est pas proposée) : rien.
    assert_eq!(check(&p, &installed_inst("v3", "modrinth")).await.unwrap(), None);
    // Version installée plus récente que la liste filtrée : jamais de retour en arrière.
    assert_eq!(check(&p, &installed_inst("v3beta", "modrinth")).await.unwrap(), None);
}

#[tokio::test]
async fn check_proposes_a_beta_when_the_installed_one_is_a_beta() {
    let mr = MockServer::start().await;
    serve_versions(
        &mr,
        vec![
            ver("v2b", "2.0-beta.2", "2026-05-01T00:00:00Z", "beta"),
            ver("v1b", "2.0-beta.1", "2026-04-01T00:00:00Z", "beta"),
        ],
    )
    .await;
    let u = check(&providers(&mr), &installed_inst("v1b", "modrinth")).await.unwrap().unwrap();
    assert_eq!(u.version_id, "v2b");
}

#[tokio::test]
async fn check_is_none_without_modrinth_origin_and_errors_on_network_failure() {
    let mr = MockServer::start().await;
    serve_versions(&mr, vec![ver("v2", "2", "2026-05-01T00:00:00Z", "release")]).await;
    let p = providers(&mr);
    let mut none = installed_inst("v1", "modrinth");
    none.pack = None;
    assert_eq!(check(&p, &none).await.unwrap(), None);
    assert_eq!(check(&p, &installed_inst("123", "curseforge")).await.unwrap(), None);
    // Version installée absente de la liste et inconnue de l'API : on ne propose rien.
    Mock::given(method("GET")).and(path("/v2/version/gone")).respond_with(ResponseTemplate::new(404)).mount(&mr).await;
    assert_eq!(check(&p, &installed_inst("gone", "modrinth")).await.unwrap(), None);
    // Hors ligne : erreur (l'appelant l'ignore).
    let dead = Providers {
        modrinth: ModrinthClient::with_base_url("http://127.0.0.1:1/v2", "test"),
        cf: CfApi::with_base("http://127.0.0.1:1", ""),
        allow_loopback: true,
    };
    assert!(check(&dead, &installed_inst("v1", "modrinth")).await.is_err());
}

#[tokio::test]
async fn check_uses_the_api_date_when_installed_version_is_not_in_the_filtered_list() {
    let mr = MockServer::start().await;
    serve_versions(
        &mr,
        vec![ver("v2", "2", "2026-05-01T00:00:00Z", "release"), ver("v0", "0.9", "2025-01-01T00:00:00Z", "release")],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/v2/version/vold"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ver("vold", "0.5", "2024-01-01T00:00:00Z", "release")))
        .mount(&mr)
        .await;
    let u = check(&providers(&mr), &installed_inst("vold", "modrinth")).await.unwrap().unwrap();
    assert_eq!(u.version_id, "v2");
}
