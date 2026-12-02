use super::*;

#[tokio::test]
async fn install_resourcepack_and_no_compatible_version() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let body = b"PK zip".to_vec();
    let mut v = mr_version(
        &mr,
        "r1",
        "RP",
        "pack.zip",
        &body,
        json!([{"project_id": "X", "dependency_type": "required"}]),
        "2024-01-01T00:00:00Z",
    );
    v["loaders"] = json!(["minecraft"]);
    Mock::given(method("GET"))
        .and(path("/v2/project/RP/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/pack.zip", &body).await;
    let e = env();
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "RP", BrowseKind::Resourcepack),
        &inst(Loader::Forge),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(r.installed, vec!["pack.zip"]);
    assert!(e.game.join("resourcepacks/pack.zip").is_file());
    assert_eq!(
        mods::read_provenance(&e.game)["resourcepacks/pack.zip"],
        Provenance { source: "modrinth".into(), id: "RP".into() }
    );

    Mock::given(method("GET"))
        .and(path("/v2/project/NONE/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&mr)
        .await;
    let err = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "NONE", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err}");
    assert!(install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "RP", BrowseKind::Modpack),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {}
    )
    .await
    .is_err());
}

/// Installe `file` (contenu `body`) comme version unique du projet `id` pour un pack de ressources ou un shader.
async fn install_pack(
    mr: &MockServer,
    cf: &MockServer,
    e: &Env,
    kind: BrowseKind,
    id: &str,
    file: &str,
    body: &[u8],
) -> Result<InstallReport> {
    let mut v = mr_version(mr, &format!("v-{file}"), id, file, body, json!([]), "2024-01-01T00:00:00Z");
    v["loaders"] = json!(["minecraft"]);
    mr.reset().await;
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(mr)
        .await;
    serve(mr, &format!("/cdn/{file}"), body).await;
    install_content(
        &providers(mr, cf),
        &input(BrowseSource::Modrinth, id, kind),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
}

#[tokio::test]
async fn new_pack_version_replaces_old_and_is_tracked() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    // Un mod du même projet (même id) et un autre shader ne doivent pas être touchés.
    std::fs::create_dir_all(e.game.join("mods")).unwrap();
    std::fs::write(e.game.join("mods/same-id.jar"), b"jar").unwrap();
    mods::record_provenance(
        &e.game,
        &[("same-id.jar".into(), Provenance { source: "modrinth".into(), id: "SH".into() })],
    )
    .unwrap();
    install_pack(&mr, &cf, &e, BrowseKind::Shader, "OTHER", "other.zip", b"O").await.unwrap();

    for (kind, dir) in [(BrowseKind::Shader, "shaderpacks"), (BrowseKind::Resourcepack, "resourcepacks")] {
        install_pack(&mr, &cf, &e, kind, "SH", "pack-r5.1.zip", b"one").await.unwrap();
        assert!(e.game.join(dir).join("pack-r5.1.zip").is_file());
        assert_eq!(mods::files_of_project_in(&e.game, dir, "modrinth", "SH"), vec!["pack-r5.1.zip"]);
        // Réinstaller le même fichier : un seul zip, pas d'erreur.
        install_pack(&mr, &cf, &e, kind, "SH", "pack-r5.1.zip", b"one").await.unwrap();
        assert_eq!(mods::files_of_project_in(&e.game, dir, "modrinth", "SH"), vec!["pack-r5.1.zip"]);
        // Nouvelle version : l'ancienne disparaît, la provenance suit.
        let r = install_pack(&mr, &cf, &e, kind, "SH", "pack-r5.2.zip", b"two").await.unwrap();
        assert_eq!(r.installed, vec!["pack-r5.2.zip"]);
        assert!(!e.game.join(dir).join("pack-r5.1.zip").exists());
        assert_eq!(std::fs::read(e.game.join(dir).join("pack-r5.2.zip")).unwrap(), b"two");
        assert_eq!(mods::files_of_project_in(&e.game, dir, "modrinth", "SH"), vec!["pack-r5.2.zip"]);
    }
    // Les deux dossiers sont indépendants, le mod et l'autre pack intacts.
    assert!(e.game.join("shaderpacks/pack-r5.2.zip").is_file() && e.game.join("resourcepacks/pack-r5.2.zip").is_file());
    assert!(e.game.join("shaderpacks/other.zip").is_file());
    assert!(e.game.join("mods/same-id.jar").is_file());
    assert_eq!(mods::files_of_project(&e.game, "modrinth", "SH"), vec!["same-id.jar"]);
    // browse_check : l'état « installé » suit les fichiers réellement présents, par dossier et par type.
    let chk = |k, id: &str| installed_check(&e.game, k, BrowseSource::Modrinth, id).installed;
    assert_eq!(chk(BrowseKind::Shader, "SH"), vec!["pack-r5.2.zip"]);
    assert_eq!(chk(BrowseKind::Resourcepack, "SH"), vec!["pack-r5.2.zip"]);
    assert!(chk(BrowseKind::Modpack, "SH").is_empty() && chk(BrowseKind::Mod, "SH").is_empty());
    assert!(chk(BrowseKind::Shader, "INCONNU").is_empty());
    assert!(installed_check(&e.game, BrowseKind::Shader, BrowseSource::Curseforge, "SH").installed.is_empty());
    std::fs::remove_file(e.game.join("shaderpacks/pack-r5.2.zip")).unwrap(); // supprimé à la main : plus « installé »
    assert!(chk(BrowseKind::Shader, "SH").is_empty());
    assert_eq!(chk(BrowseKind::Resourcepack, "SH"), vec!["pack-r5.2.zip"]);
    std::fs::write(e.game.join("shaderpacks/pack-r5.2.zip"), b"two").unwrap();
    let n = std::fs::read_dir(e.game.join("shaderpacks")).unwrap().count();
    assert_eq!(n, 2, "pack-r5.2.zip et other.zip seulement");
}

#[tokio::test]
async fn refuses_bad_hosts_names_and_custom_conflict() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let strict = Providers { allow_loopback: false, ..providers(&mr, &cf) };
    let mut v = mr_version(&mr, "m1", "MAIN", "x.jar", b"x", json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v.clone()])))
        .mount(&mr)
        .await;
    let e = env();
    let err = install_content(
        &strict,
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("hôte"), "{err}");

    for bad in ["../evil.jar", "a/b.jar", "evil.exe", "x.txt"] {
        v["files"][0]["filename"] = json!(bad);
        mr.reset().await;
        Mock::given(method("GET"))
            .and(path("/v2/project/MAIN/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([v.clone()])))
            .mount(&mr)
            .await;
        assert!(
            install_content(
                &providers(&mr, &cf),
                &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
                &inst(Loader::Fabric),
                &e.game,
                &e.store,
                &e.index,
                &dlo(),
                &|_, _, _| {}
            )
            .await
            .is_err(),
            "{bad}"
        );
    }

    // Un mod « custom » de même nom n'est pas écrasé.
    v["files"][0]["filename"] = json!("x.jar");
    mr.reset().await;
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/x.jar", b"x").await;
    std::fs::create_dir_all(e.game.join("mods")).unwrap();
    std::fs::write(e.game.join("mods/x.jar"), b"mine").unwrap();
    mods::record_provenance(&e.game, &[("x.jar".into(), Provenance { source: "custom".into(), id: String::new() })])
        .unwrap();
    assert!(install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {}
    )
    .await
    .is_err());
    assert_eq!(std::fs::read(e.game.join("mods/x.jar")).unwrap(), b"mine");
}
