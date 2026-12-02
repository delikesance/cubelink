use super::*;

#[tokio::test]
async fn search_modrinth_maps_hits_and_clamps_limit() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
            .and(path("/v2/search"))
            .and(query_param("limit", "50"))
            .and(query_param("index", "downloads"))
            .and(query_param("facets", r#"[["versions:1.20.1"],["categories:fabric"],["project_type:mod"]]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
                {"project_id": "P1", "slug": "sodium", "title": "Sodium", "description": "fast", "downloads": 7, "icon_url": "https://cdn.modrinth.com/i.png", "author": "jelly"}
            ], "total_hits": 321})))
            .expect(1)
            .mount(&mr)
            .await;
    let q = BrowseQuery {
        source: BrowseSource::Modrinth,
        kind: BrowseKind::Mod,
        query: " ".into(),
        minecraft: Some("1.20.1".into()),
        loader: Some("fabric".into()),
        sort: Some("downloads".into()),
        offset: 0,
        limit: 500,
    };
    let r = search(&providers(&mr, &cf), &q).await.unwrap();
    assert_eq!(r.total, 321);
    let h = &r.hits[0];
    assert_eq!(
        (h.id.as_str(), h.name.as_str(), h.author.as_str(), h.downloads, h.downloadable),
        ("P1", "Sodium", "jelly", 7, true)
    );
    assert_eq!(h.page_url, "https://modrinth.com/mod/sodium");
    assert_eq!(h.icon_url.as_deref(), Some("https://cdn.modrinth.com/i.png"));
    let v = serde_json::to_value(h).unwrap();
    assert_eq!((v["source"].as_str(), v["kind"].as_str()), (Some("modrinth"), Some("mod")));
}

#[tokio::test]
async fn search_curseforge_flags_non_distributable_and_ignores_loader_for_shaders() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(query_param("classId", "6552"))
            .and(query_param("index", "10"))
            .and(query_param("pageSize", "5"))
            .and(query_param("sortField", "3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
                {"id": 11, "name": "Shade", "summary": "s", "links": {"websiteUrl": "https://www.curseforge.com/minecraft/shaders/shade"},
                 "authors": [{"name": "a"}], "logo": {"thumbnailUrl": "https://media.forgecdn.net/x.png"}, "downloadCount": 1500.7, "allowModDistribution": false},
                {"id": 12, "name": "Open", "downloadCount": 1.0}
            ], "pagination": {"totalCount": 2}})))
            .expect(1)
            .mount(&cf)
            .await;
    let q = BrowseQuery {
        source: BrowseSource::Curseforge,
        kind: BrowseKind::Shader,
        query: "".into(),
        minecraft: None,
        loader: Some("fabric".into()),
        sort: Some("updated".into()),
        offset: 10,
        limit: 5,
    };
    let r = search(&providers(&mr, &cf), &q).await.unwrap();
    assert_eq!(r.total, 2);
    assert!(!r.hits[0].downloadable && r.hits[1].downloadable);
    assert_eq!((r.hits[0].downloads, r.hits[0].id.as_str()), (1500, "11"));
    assert_eq!(r.hits[1].page_url, "https://www.curseforge.com/minecraft");
    // Entrées invalides.
    let bad = BrowseQuery { loader: Some("zzz".into()), kind: BrowseKind::Mod, ..q.clone() };
    assert!(search(&providers(&mr, &cf), &bad).await.is_err());
    let bad = BrowseQuery { minecraft: Some("1.20/../x".into()), ..q };
    assert!(search(&providers(&mr, &cf), &bad).await.is_err());
}

fn quilt_query(source: BrowseSource, kind: BrowseKind, loader: &str) -> BrowseQuery {
    BrowseQuery {
        source,
        kind,
        query: "sodium".into(),
        minecraft: Some("1.20.1".into()),
        loader: Some(loader.into()),
        sort: None,
        offset: 0,
        limit: 5,
    }
}

#[tokio::test]
async fn search_modrinth_quilt_includes_fabric_for_mods_but_not_modpacks() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let empty = || ResponseTemplate::new(200).set_body_json(json!({"hits": [], "total_hits": 0}));
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param(
            "facets",
            r#"[["versions:1.20.1"],["categories:quilt","categories:fabric"],["project_type:mod"]]"#,
        ))
        .respond_with(empty())
        .expect(1)
        .mount(&mr)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param("facets", r#"[["versions:1.20.1"],["categories:quilt"],["project_type:modpack"]]"#))
        .respond_with(empty())
        .expect(1)
        .mount(&mr)
        .await;
    let p = providers(&mr, &cf);
    search(&p, &quilt_query(BrowseSource::Modrinth, BrowseKind::Mod, "quilt")).await.unwrap();
    search(&p, &quilt_query(BrowseSource::Modrinth, BrowseKind::Modpack, "quilt")).await.unwrap();
}

#[tokio::test]
async fn search_curseforge_quilt_sends_no_loader_filter_fabric_keeps_it() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let empty = || ResponseTemplate::new(200).set_body_json(json!({"data": [], "pagination": {"totalCount": 0}}));
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(query_param("modLoaderType", "4"))
        .respond_with(empty())
        .expect(1)
        .mount(&cf)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(query_param("modLoaderType", "5"))
        .respond_with(empty())
        .expect(1)
        .mount(&cf)
        .await;
    Mock::given(method("GET")).and(path("/v1/mods/search")).respond_with(empty()).expect(1).mount(&cf).await;
    let p = providers(&mr, &cf);
    search(&p, &quilt_query(BrowseSource::Curseforge, BrowseKind::Mod, "fabric")).await.unwrap();
    // Modpack Quilt : loader exact (5).
    search(&p, &quilt_query(BrowseSource::Curseforge, BrowseKind::Modpack, "quilt")).await.unwrap();
    // Mod Quilt : aucun modLoaderType (reçu par le mock sans matcher).
    search(&p, &quilt_query(BrowseSource::Curseforge, BrowseKind::Mod, "quilt")).await.unwrap();
    let reqs = cf.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(!reqs[2].url.query().unwrap_or("").contains("modLoaderType"), "{:?}", reqs[2].url);
}

#[tokio::test]
async fn versions_modrinth_sorted_filtered_and_cf_downloadable() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let a = mr_version(&mr, "old", "P", "a-1.jar", b"1", json!([]), "2023-01-01T00:00:00Z");
    let mut b = mr_version(&mr, "new", "P", "a-2.jar", b"2", json!([]), "2024-01-01T00:00:00Z");
    b["loaders"] = json!(["fabric", "quilt"]);
    let mut c = mr_version(&mr, "forge", "P", "a-f.jar", b"3", json!([]), "2025-01-01T00:00:00Z");
    c["loaders"] = json!(["forge"]);
    Mock::given(method("GET"))
        .and(path("/v2/project/P/version"))
        .and(query_param("loaders", r#"["fabric"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([a, c, b])))
        .mount(&mr)
        .await;
    let p = providers(&mr, &cf);
    let v = versions(&p, "modrinth", "P", "mod", Some("1.20.1"), Some("fabric")).await.unwrap();
    assert_eq!(v.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["new", "old"]);
    assert_eq!(v[0].name, "v new");
    assert!(v[0].downloadable);
    assert!(versions(&p, "nope", "P", "mod", None, None).await.is_err());
    assert!(versions(&p, "modrinth", "P", "weird", None, None).await.is_err());

    Mock::given(method("GET"))
            .and(path("/v1/mods/9/files"))
            .and(query_param("modLoaderType", "4"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
                {"id": 1, "displayName": "A", "fileName": "a.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.20.1", "Fabric"]},
                {"id": 2, "displayName": "B", "fileName": "b.jar", "fileDate": "2024-02-01T00:00:00Z", "downloadUrl": "https://edge.forgecdn.net/b.jar", "gameVersions": ["1.20.1", "Fabric"]},
                {"id": 3, "displayName": "C", "fileName": "c.jar", "fileDate": "2024-03-01T00:00:00Z", "downloadUrl": "https://edge.forgecdn.net/c.jar", "gameVersions": ["1.19.2", "Fabric"]}
            ]})))
            .mount(&cf)
            .await;
    let v = versions(&p, "curseforge", "9", "mod", Some("1.20.1"), Some("fabric")).await.unwrap();
    assert_eq!(v.iter().map(|x| (x.id.as_str(), x.downloadable)).collect::<Vec<_>>(), vec![("2", true), ("1", false)]);
    assert_eq!(v[0].minecraft, vec!["1.20.1"]);
    assert_eq!(v[0].loaders, vec!["fabric"]);
}
