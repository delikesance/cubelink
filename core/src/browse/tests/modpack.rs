use super::*;

#[tokio::test]
async fn fetch_modpack_downloads_for_both_sources() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let body = b"PK mrpack".to_vec();
    let v = mr_version(&mr, "pk1", "PACK", "My Pack-1.mrpack", &body, json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/version/pk1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v))
        .mount(&mr)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/My%20Pack-1.mrpack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&mr)
        .await;
    let e = env();
    let tmp = e.store.join("tmp-browse");
    let mut i = input(BrowseSource::Modrinth, "PACK", BrowseKind::Modpack);
    i.version_id = Some("pk1".into());
    i.instance_id = None;
    let (f, origin) =
        fetch_modpack(&providers(&mr, &cf), &i, &e.store, &e.index, &tmp, &dlo(), &|_, _, _| {}).await.unwrap();
    assert_eq!(origin, PackOrigin { source: "modrinth".into(), project_id: "PACK".into(), version_id: "pk1".into() });
    assert_eq!(f.file_name().unwrap(), "My Pack-1.mrpack");
    assert_eq!(std::fs::read(&f).unwrap(), body);

    let zip_body = b"PK cf".to_vec();
    Mock::given(method("GET"))
        .and(path("/v1/mods/50/files/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"data": {"id": 7, "modId": 50, "fileName": "pack.zip", "fileDate": "2024-01-01T00:00:00Z",
                "downloadUrl": format!("{}/dl/pack.zip", cf.uri()), "gameVersions": []}}),
        ))
        .mount(&cf)
        .await;
    serve(&cf, "/dl/pack.zip", &zip_body).await;
    let ci = BrowseInstallInput {
        source: BrowseSource::Curseforge,
        id: "50".into(),
        kind: BrowseKind::Modpack,
        version_id: Some("7".into()),
        instance_id: None,
        ram_mb: None,
    };
    let (f, origin) =
        fetch_modpack(&providers(&mr, &cf), &ci, &e.store, &e.index, &tmp, &dlo(), &|_, _, _| {}).await.unwrap();
    assert_eq!(origin, PackOrigin { source: "curseforge".into(), project_id: "50".into(), version_id: "7".into() });
    assert_eq!(std::fs::read(f).unwrap(), zip_body);
}

#[tokio::test]
async fn fetch_modpack_reports_the_version_it_really_picked() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let body = b"PK mrpack".to_vec();
    // Sans version demandée : la plus récente compatible, et c'est elle qu'on enregistre.
    let old = mr_version(&mr, "old", "PACK", "p-1.mrpack", &body, json!([]), "2023-01-01T00:00:00Z");
    let new = mr_version(&mr, "new", "PACK", "p-2.mrpack", &body, json!([]), "2024-06-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/mon-pack/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([old, new])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/p-2.mrpack", &body).await;
    let e = env();
    let mut i = input(BrowseSource::Modrinth, "mon-pack", BrowseKind::Modpack);
    i.instance_id = None;
    let (f, origin) =
        fetch_modpack(&providers(&mr, &cf), &i, &e.store, &e.index, &e.store.join("tmp-pick"), &dlo(), &|_, _, _| {})
            .await
            .unwrap();
    assert_eq!(f.file_name().unwrap(), "p-2.mrpack");
    // Le project_id est celui du projet (pas le slug saisi), la version celle du fichier téléchargé.
    assert_eq!(origin, PackOrigin { source: "modrinth".into(), project_id: "PACK".into(), version_id: "new".into() });
}

#[tokio::test]
async fn resolve_pack_origin_by_hash() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("pack.mrpack");
    std::fs::write(&file, b"contenu du pack").unwrap();
    let sha1 = crate::unknown_mods::sha1_hex(b"contenu du pack");
    let v = mr_version(&mr, "VER9", "PROJ9", "pack.mrpack", b"x", json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path(format!("/v2/version_file/{sha1}")))
        .and(query_param("algorithm", "sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v))
        .expect(1)
        .mount(&mr)
        .await;
    let o = resolve_pack_origin(&providers(&mr, &cf), &file).await.unwrap();
    assert_eq!(o, PackOrigin { source: "modrinth".into(), project_id: "PROJ9".into(), version_id: "VER9".into() });
}

#[tokio::test]
async fn resolve_pack_origin_is_none_when_unknown_or_failing() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("pack.mrpack");
    std::fs::write(&file, b"pack maison").unwrap();
    // Inconnu de Modrinth (404) : pas d'origine, pas d'erreur.
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(404)).mount(&mr).await;
    assert_eq!(resolve_pack_origin(&providers(&mr, &cf), &file).await, None);
    // Erreur serveur : idem.
    let mr2 = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&mr2).await;
    assert_eq!(resolve_pack_origin(&providers(&mr2, &cf), &file).await, None);
    // Fichier illisible : idem.
    assert_eq!(resolve_pack_origin(&providers(&mr, &cf), &d.path().join("absent.mrpack")).await, None);
}
