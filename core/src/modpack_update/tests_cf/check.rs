use super::*;

#[tokio::test]
async fn check_proposes_the_newest_compatible_non_server_release() {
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

    let u = check(&cf_providers(&s, "k"), &installed("1")).await.unwrap().unwrap();

    assert_eq!(u.version_id, "2");
    assert_eq!(u.published, "2024-03-01T00:00:00Z");
}

#[tokio::test]
async fn check_proposes_a_beta_only_when_the_installed_one_is_a_beta() {
    let s = MockServer::start().await;
    mount_files(
        &s,
        vec![
            cf_file(1, "2024-01-01T00:00:00Z", 2, false, "1.21.1"),
            cf_file(3, "2024-04-01T00:00:00Z", 3, false, "1.21.1"),
        ],
    )
    .await;

    let u = check(&cf_providers(&s, "k"), &installed("1")).await.unwrap().unwrap();

    assert_eq!(u.version_id, "3");
}

#[tokio::test]
async fn check_is_none_when_up_to_date_or_the_newest_is_a_server_pack() {
    let s = MockServer::start().await;
    mount_files(
        &s,
        vec![
            cf_file(1, "2024-01-01T00:00:00Z", 1, false, "1.21.1"),
            cf_file(3, "2024-04-01T00:00:00Z", 2, false, "1.21.1"),
            cf_file(4, "2024-05-01T00:00:00Z", 1, true, "1.21.1"),
        ],
    )
    .await;
    let p = cf_providers(&s, "k");

    assert_eq!(check(&p, &installed("1")).await.unwrap(), None);
    assert_eq!(check(&p, &installed("3")).await.unwrap(), None, "jamais plus ancienne que l'installée");
}

#[tokio::test]
async fn check_is_none_without_api_key_and_never_calls_the_api() {
    let s = MockServer::start().await;
    mount_files(
        &s,
        vec![
            cf_file(1, "2024-01-01T00:00:00Z", 1, false, "1.21.1"),
            cf_file(2, "2024-03-01T00:00:00Z", 1, false, "1.21.1"),
        ],
    )
    .await;

    assert_eq!(check(&cf_providers(&s, ""), &installed("1")).await.unwrap(), None);
    assert!(s.received_requests().await.unwrap().is_empty());
}

// ---------- Relecture : renommage d'un mod non redistribuable, annulation sans empreinte, mod désactivé ----------
