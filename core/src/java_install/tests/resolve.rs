use super::*;

#[tokio::test]
async fn resolve_nominal_et_erreurs() {
    let server = MockServer::start().await;
    let body = serde_json::json!([{ "binary": { "package": {
            "link": "https://x/jre.zip", "size": 42, "checksum": "ABCD", "name": "jre.zip" } } }]);
    Mock::given(method("GET"))
        .and(path("/v3/assets/latest/21/hotspot"))
        .and(query_param("image_type", "jre"))
        .and(query_param("os", "windows"))
        .and(query_param("architecture", "x64"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    let p = resolve_package_from(&server.uri(), 21, "windows", "x64").await.unwrap();
    assert_eq!(
        (p.url.as_str(), p.size, p.sha256.as_str(), p.filename.as_str()),
        ("https://x/jre.zip", 42, "abcd", "jre.zip")
    );
    // 17 non mocké : 404 de wiremock.
    assert!(matches!(resolve_package_from(&server.uri(), 17, "windows", "x64").await, Err(Error::NotFound(_))));
    assert!(matches!(resolve_package_from(&server.uri(), 11, "windows", "x64").await, Err(Error::Invalid(_))));
}

#[test]
fn java_16_se_installe_en_17() {
    assert_eq!(installable_major(16), 17);
    for m in [8, 11, 17, 21, 25] {
        assert_eq!(installable_major(m), m);
    }
}

/// Non-régression #47 : Minecraft 1.17.x exige Java 16, absent d'Adoptium. Sur une machine
/// sans Java 17, on demande le JRE 17 (jamais /latest/16/), on l'installe dans `jre-17`,
/// et `select_for(16, ..)` le retrouve ensuite.
#[tokio::test]
async fn java_16_requis_installe_le_jre_17() {
    let server = MockServer::start().await;
    let exe = format!("jdk-17.0.13+11-jre/{}", java_exe_rel());
    let data = fake_zip(&[(&exe, b"fake java"), ("jdk-17.0.13+11-jre/release", b"JAVA_VERSION=\"17.0.13\"")]);
    let body = serde_json::json!([{ "binary": { "package": {
            "link": format!("{}/dl/jre.zip", server.uri()), "size": data.len(),
            "checksum": hex::encode(Sha256::digest(&data)), "name": "jre.zip" } } }]);
    Mock::given(method("GET"))
        .and(path("/v3/assets/latest/17/hotspot"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v3/assets/latest/16/hotspot"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    serve(&server, data).await;

    let p = resolve_package_from(&server.uri(), 16, "linux", "x64").await.unwrap();
    assert_eq!(p.major, 17);
    let root = tempfile::tempdir().unwrap();
    let inst =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(17))))
            .await
            .unwrap();
    assert_eq!(inst.major, 17);
    assert_eq!(inst.home, root.path().join("jre-17"));
    assert!(inst.java_exe.is_file());

    let found = crate::java::find_installed(&[root.path().to_path_buf()]);
    let sel = crate::java::select_for(16, &found).expect("le JRE 17 installé doit servir pour 16");
    assert_eq!(sel.major, 17);
}

/// Non-régression #76 : un Java 8 32 bits seul (ex. `Program Files (x86)\\Java`) n'est pas
/// sélectionné sur un hôte 64 bits ; l'appelant installe alors le JRE 8 Adoptium 64 bits,
/// que `select_for` retrouve ensuite (à côté du 32 bits, quel que soit l'ordre).
#[cfg(target_pointer_width = "64")]
#[tokio::test]
async fn java_32_bits_seul_declenche_l_installation_64_bits() {
    let server = MockServer::start().await;
    let exe = format!("jdk8u402-b06-jre/{}", java_exe_rel());
    let data = fake_zip(&[
        (&exe, b"fake java"),
        ("jdk8u402-b06-jre/release", b"JAVA_VERSION=\"1.8.0_402\"\nOS_ARCH=\"amd64\"\n"),
    ]);
    let body = serde_json::json!([{ "binary": { "package": {
            "link": format!("{}/dl/jre.zip", server.uri()), "size": data.len(),
            "checksum": hex::encode(Sha256::digest(&data)), "name": "jre.zip" } } }]);
    Mock::given(method("GET"))
        .and(path("/v3/assets/latest/8/hotspot"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1)
        .mount(&server)
        .await;
    serve(&server, data).await;

    let root = tempfile::tempdir().unwrap();
    let x86 = root.path().join("x86").join("jre1.8.0_401");
    std::fs::create_dir_all(x86.join("bin")).unwrap();
    std::fs::write(x86.join("bin").join("java"), b"").unwrap();
    std::fs::write(x86.join("release"), "JAVA_VERSION=\"1.8.0_401\"\nOS_ARCH=\"i586\"\n").unwrap();
    let dirs = vec![root.path().join("x86")];
    let found = crate::java::find_installed(&dirs);
    assert!(crate::java::select_for(8, &found).is_none(), "le Java 32 bits ne doit pas être choisi");

    let p = resolve_package_from(&server.uri(), 8, "linux", "x64").await.unwrap();
    let managed = root.path().join("managed");
    let inst = install_with(&p, &managed, |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(8))))
        .await
        .unwrap();
    assert_eq!(inst.major, 8);

    let mut found = crate::java::find_installed(&[root.path().join("x86"), managed]);
    assert_eq!(found.len(), 2);
    for _ in 0..2 {
        let sel = crate::java::select_for(8, &found).expect("le JRE 64 bits installé doit servir");
        assert_eq!(sel.path, inst.java_exe);
        found.reverse();
    }
}
