use super::*;

#[tokio::test]
async fn curseforge_pack_end_to_end_without_key() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/files/0/77/abc%20d.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 1, 77, "/files/0/77/abc%20d.jar?api-key=zz").await;
    let manifest = cf_manifest(serde_json::json!([{"projectID": 1, "fileID": 77, "required": true}]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest), ("overrides/config/y.toml", b"b=2")]);
    assert_eq!(detect(&pack).unwrap(), PackKind::CurseForge);
    let r = run_cf(&e, &pack).await.unwrap();
    assert!(r.missing.is_empty(), "{:?}", r.missing);
    assert_eq!(r.instance.name, "CF Pack");
    assert_eq!(r.instance.loader, LoaderSpec { loader: Loader::Forge, version: "47.2.0".into() });
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/abc d.jar")).unwrap(), b"abc");
    assert_eq!(std::fs::read(g.join("config/y.toml")).unwrap(), b"b=2");
}

#[tokio::test]
async fn curseforge_missing_mod_does_not_fail_import() {
    let e = env().await;
    // 1 : OK ; 2 : 404 ; 3 : redirection vers un hôte non autorisé ; 4 : CDN qui répond 404.
    Mock::given(method("GET"))
        .and(path("/files/0/1/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ok".to_vec()))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/0/4/gone.jar"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 1, 1, "/files/0/1/ok.jar").await;
    Mock::given(method("GET"))
        .and(path("/api/v1/mods/2/files/2/download"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/mods/3/files/3/download"))
        .respond_with(ResponseTemplate::new(307).insert_header("Location", "https://evil.example.com/files/0/3/x.jar"))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 4, 4, "/files/0/4/gone.jar").await;
    let manifest = cf_manifest(serde_json::json!([
        {"projectID": 1, "fileID": 1}, {"projectID": 2, "fileID": 2}, {"projectID": 3, "fileID": 3}, {"projectID": 4, "fileID": 4}
    ]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest)]);
    let r = run_cf(&e, &pack).await.unwrap();
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/ok.jar")).unwrap(), b"ok");
    let mut miss = r.missing.clone();
    miss.sort();
    assert_eq!(miss, vec!["gone.jar", "projet 2 / fichier 2", "projet 3 / fichier 3"]);
    assert_eq!(e.instances.list().len(), 1);
}

#[tokio::test]
async fn curseforge_skips_mod_already_in_overrides() {
    let e = env().await;
    // Le CDN ne doit jamais être appelé : le jar est dans les overrides.
    Mock::given(method("GET"))
        .and(path("/files/0/9/in.jar"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&e.server)
        .await;
    cf_redirect(&e, 9, 9, "/files/0/9/in.jar").await;
    let manifest = cf_manifest(serde_json::json!([{"projectID": 9, "fileID": 9}]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest), ("overrides/mods/in.jar", b"embarque")]);
    let r = run_cf(&e, &pack).await.unwrap();
    assert!(r.missing.is_empty());
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/in.jar")).unwrap(), b"embarque");
}

#[tokio::test]
async fn curseforge_cancel_rolls_back() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/files/0/1/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ok".to_vec()))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 1, 1, "/files/0/1/ok.jar").await;
    let manifest = cf_manifest(serde_json::json!([{"projectID": 1, "fileID": 1}]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest)]);
    let cf = CfResolver::with_base_url(e.server.uri());
    let r =
        import_curseforge(&pack, &cf, &e.instances, &e.store, &e.idx, &opts(), None, Arc::new(AtomicBool::new(true)))
            .await;
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(e.instances.list().is_empty());
}

// ---------- Provenance (#51) ----------
