
#[test]
fn file_with_null_server_pack_and_release_type_is_read() {
    let f: CfFile = serde_json::from_value(serde_json::json!({
        "id": 7, "fileName": "a.jar", "isServerPack": null, "releaseType": null
    }))
    .unwrap();
    assert!(!f.is_server_pack);
    assert_eq!(f.release_type, 0);
}

use super::*;
use serde_json::json;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn search_sends_filters_and_parses() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(header("x-api-key", "k"))
        .and(query_param("gameId", "432"))
        .and(query_param("classId", "6"))
        .and(query_param("searchFilter", "jei"))
        .and(query_param("gameVersion", "1.20.1"))
        .and(query_param("modLoaderType", "4"))
        .and(query_param("sortField", "6"))
        .and(query_param("sortOrder", "desc"))
        .and(query_param("index", "20"))
        .and(query_param("pageSize", "10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": 5, "name": "JEI", "summary": "s", "slug": "jei",
                      "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei"},
                      "authors": [{"name": "mezz"}], "logo": {"thumbnailUrl": "https://media.forgecdn.net/t.png"},
                      "downloadCount": 12345.0, "allowModDistribution": false}],
            "pagination": {"index": 20, "pageSize": 10, "resultCount": 1, "totalCount": 99}
        })))
        .expect(1)
        .mount(&s)
        .await;
    let c = CfApi::with_base(s.uri(), "k");
    let r = c.search(CLASS_MOD, "jei", Some("1.20.1"), Some(4), sort_field(Some("downloads")), 20, 10).await.unwrap();
    assert_eq!(r.data[0].id, 5);
    assert_eq!(r.data[0].authors[0].name, "mezz");
    assert_eq!(r.data[0].allow_mod_distribution, Some(false));
    assert_eq!(r.pagination.unwrap().total_count, 99);
}

#[tokio::test]
async fn files_sorted_newest_first_and_helpers() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
            .and(path("/v1/mods/7/files"))
            .and(query_param("gameVersion", "1.20.1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
                {"id": 1, "modId": 7, "displayName": "old", "fileName": "a-1.jar", "fileDate": "2023-01-01T00:00:00Z", "downloadUrl": null,
                 "gameVersions": ["1.20.1", "Fabric", "Client"], "hashes": []},
                {"id": 2, "modId": 7, "displayName": "new", "fileName": "a-2.jar", "fileDate": "2024-01-01T00:00:00Z",
                 "downloadUrl": "https://edge.forgecdn.net/files/1/2/a-2.jar", "fileLength": 9,
                 "gameVersions": ["1.20.1", "NeoForge"], "hashes": [{"value": "AB", "algo": 1}, {"value": "cd", "algo": 2}],
                 "dependencies": [{"modId": 9, "relationType": 3}, {"modId": 10, "relationType": 2}]}
            ]})))
            .mount(&s)
            .await;
    let f = CfApi::with_base(s.uri(), "k").mod_files(7, Some("1.20.1"), None).await.unwrap();
    assert_eq!(f[0].id, 2);
    assert_eq!(f[0].sha1(), "ab");
    assert_eq!(f[0].loaders(), vec!["neoforge"]);
    assert_eq!(f[0].minecraft_versions(), vec!["1.20.1"]);
    assert_eq!(f[0].dependencies.iter().filter(|d| d.relation_type == REL_REQUIRED).count(), 1);
    assert!(f[1].url().is_none());
    assert_eq!(f[1].loaders(), vec!["fabric"]);
}

#[tokio::test]
async fn errors_without_key_or_on_status() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).and(path("/v1/mods/1/files/2")).respond_with(ResponseTemplate::new(404)).mount(&s).await;
    Mock::given(method("GET")).and(path("/v1/mods/search")).respond_with(ResponseTemplate::new(403)).mount(&s).await;
    let nokey = CfApi::with_base(s.uri(), "");
    assert!(!nokey.has_key());
    match nokey.search(CLASS_MOD, "", None, None, 1, 0, 5).await.unwrap_err() {
        Error::Invalid(m) => assert!(m.contains("clé"), "{m}"),
        e => panic!("{e:?}"),
    }
    let c = CfApi::with_base(s.uri(), "k");
    assert!(matches!(c.file(1, 2).await, Err(Error::NotFound(_))));
    assert!(matches!(c.search(CLASS_MOD, "", None, None, 1, 0, 5).await, Err(Error::Network(_))));
}

#[test]
fn murmur2_ignores_whitespace_and_is_stable() {
    let a = murmur2_fingerprint(b"abc def\r\n\tghi");
    assert_eq!(a, murmur2_fingerprint(b"abcdefghi"));
    assert_ne!(a, murmur2_fingerprint(b"abcdefghj"));
    // Toutes les longueurs de queue (0 à 3) fonctionnent.
    let hs: std::collections::HashSet<u32> = (0..9).map(|n| murmur2_fingerprint(&vec![b'x'; n])).collect();
    assert_eq!(hs.len(), 9);
}

#[tokio::test]
async fn fingerprints_post_and_parse() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints/432"))
        .and(header("x-api-key", "k"))
        .and(wiremock::matchers::body_json(json!({"fingerprints": [1, 2]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"exactMatches": [
                {"id": 306612, "file": {"id": 9, "modId": 306612, "fileName": "a.jar", "fileFingerprint": 2}}
            ], "exactFingerprints": [2]}})))
        .expect(1)
        .mount(&s)
        .await;
    let c = CfApi::with_base(s.uri(), "k");
    let m = c.fingerprints(&[1, 2]).await.unwrap();
    assert_eq!((m[0].id, m[0].file.file_fingerprint), (306612, 2));
    assert!(c.fingerprints(&[]).await.unwrap().is_empty());
}

#[test]
fn loader_and_sort_mapping() {
    assert_eq!(loader_type(Loader::Fabric), Some(4));
    assert_eq!(loader_type(Loader::NeoForge), Some(6));
    assert_eq!(loader_type(Loader::Quilt), Some(5));
    assert_eq!(loader_type(Loader::Forge), Some(1));
    assert_eq!(loader_type(Loader::Vanilla), None);
    assert_eq!((sort_field(None), sort_field(Some("downloads")), sort_field(Some("updated"))), (1, 6, 3));
}
