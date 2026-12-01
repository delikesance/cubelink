use super::*;

#[tokio::test]
async fn install_modrinth_mod_with_required_dependency() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let (main_body, dep_body) = (b"MAIN JAR".to_vec(), b"DEP JAR".to_vec());
    let deps = json!([
        {"project_id": "DEP", "version_id": null, "dependency_type": "required"},
        {"project_id": "OPT", "version_id": null, "dependency_type": "optional"}
    ]);
    let v = mr_version(&mr, "m1", "MAIN", "main-1.0.jar", &main_body, deps, "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    let dv = mr_version(&mr, "d1", "DEP", "dep-2.jar", &dep_body, json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/DEP/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([dv])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/main-1.0.jar", &main_body).await;
    serve(&mr, "/cdn/dep-2.jar", &dep_body).await;
    let e = env();
    let prog = std::sync::Mutex::new(Vec::new());
    let cb = |d: u32, t: u32, l: &str| prog.lock().unwrap().push((d, t, l.to_string()));
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &cb,
    )
    .await
    .unwrap();
    assert_eq!(r.installed.len(), 2);
    assert!(r.installed.contains(&"main-1.0.jar".to_string()) && r.installed.contains(&"dep-2.jar".to_string()));
    assert!(r.missing.is_empty());
    assert_eq!(std::fs::read(e.game.join("mods/main-1.0.jar")).unwrap(), main_body);
    assert_eq!(std::fs::read(e.game.join("mods/dep-2.jar")).unwrap(), dep_body);
    assert!(!e.game.join("mods/opt.jar").exists());
    let prov = mods::read_provenance(&e.game);
    assert_eq!(prov["main-1.0.jar"], Provenance { source: "modrinth".into(), id: "MAIN".into() });
    assert_eq!(prov["dep-2.jar"].id, "DEP");
    {
        let pr = prog.lock().unwrap();
        assert_eq!(pr.first().map(|x| (x.0, x.1)), Some((0, 2)));
        assert_eq!(pr.last().map(|x| (x.0, x.1)), Some((2, 2)));
        // Réinstaller une version plus récente retire l'ancienne.
    }

    let v2 = mr_version(&mr, "m2", "MAIN", "main-2.0.jar", b"NEW", json!([]), "2025-01-01T00:00:00Z");
    mr.reset().await;
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v2])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/main-2.0.jar", b"NEW").await;
    install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap();
    assert!(!e.game.join("mods/main-1.0.jar").exists() && e.game.join("mods/main-2.0.jar").is_file());
    assert!(e.game.join("mods/dep-2.jar").is_file());
}

#[tokio::test]
async fn hash_mismatch_installs_nothing() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let v = mr_version(&mr, "m1", "MAIN", "x.jar", b"expected", json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/x.jar", b"tampered").await;
    let e = env();
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await;
    assert!(r.is_err());
    assert!(!e.game.join("mods").exists() || std::fs::read_dir(e.game.join("mods")).unwrap().count() == 0);
}

#[tokio::test]
async fn install_curseforge_mod_with_dep_and_non_downloadable() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let (body, dep_body) = (b"CF MOD".to_vec(), b"CF DEP".to_vec());
    let files = json!({"data": [
        {"id": 100, "modId": 1, "displayName": "M", "fileName": "cfmod.jar", "fileDate": "2024-01-01T00:00:00Z",
         "downloadUrl": format!("{}/dl/cfmod.jar", cf.uri()), "fileLength": body.len(), "hashes": [],
         "gameVersions": ["1.20.1", "Fabric"],
         "dependencies": [{"modId": 2, "relationType": 3}, {"modId": 3, "relationType": 3}, {"modId": 4, "relationType": 2}]}
    ]});
    let dep_files = json!({"data": [
        {"id": 200, "modId": 2, "fileName": "cfdep.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": format!("{}/dl/cfdep.jar", cf.uri()),
         "gameVersions": ["1.20.1", "Fabric"]}
    ]});
    let closed = json!({"data": [
        {"id": 300, "modId": 3, "fileName": "closed.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.20.1", "Fabric"]}
    ]});
    for (m, b) in [(1, files), (2, dep_files), (3, closed)] {
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{m}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_json(b))
            .mount(&cf)
            .await;
    }
    serve(&cf, "/dl/cfmod.jar", &body).await;
    serve(&cf, "/dl/cfdep.jar", &dep_body).await;
    let e = env();
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Curseforge, "1", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(r.installed.len(), 2);
    assert_eq!(r.missing.len(), 1, "{:?}", r.missing);
    assert!(r.missing[0].contains('3'));
    assert!(e.game.join("mods/cfmod.jar").is_file() && e.game.join("mods/cfdep.jar").is_file());
    assert_eq!(mods::read_provenance(&e.game)["cfdep.jar"], Provenance { source: "curseforge".into(), id: "2".into() });

    // Fichier principal non téléchargeable : refus clair, rien n'est posé.
    Mock::given(method("GET")).and(path("/v1/mods/9/files")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 900, "modId": 9, "fileName": "x.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.20.1", "Fabric"]}
        ]}))).mount(&cf).await;
    let e2 = env();
    let err = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Curseforge, "9", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e2.game,
        &e2.store,
        &e2.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("CurseForge"), "{err}");
    assert!(!e2.game.join("mods").exists());
}
