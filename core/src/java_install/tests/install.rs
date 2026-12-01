use super::*;

#[tokio::test]
async fn installation_nominale_puis_idempotente() {
    let server = MockServer::start().await;
    let data = jre_zip();
    Mock::given(method("GET"))
        .and(path("/dl/jre.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.clone()))
        .expect(1)
        .mount(&server)
        .await;
    let root = tempfile::tempdir().unwrap();
    let p = pkg(&server, &data);
    let calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let c = calls.clone();
    let inst = install_with(
        &p,
        root.path(),
        move |_, _| {
            c.fetch_add(1, Ordering::SeqCst);
        },
        Arc::new(AtomicBool::new(false)),
        Arc::new(FakeProbe(Some(21))),
    )
    .await
    .unwrap();
    assert!(calls.load(Ordering::SeqCst) > 0);
    assert_eq!(inst.major, 21);
    assert_eq!(inst.home, root.path().join("jre-21"));
    assert!(inst.java_exe.is_file());
    assert_eq!(leftovers(root.path()), vec!["jre-21".to_string()]);
    // Deuxième appel : le mock n'admet qu'une requête (expect(1) vérifié à la fermeture).
    let again =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21))))
            .await
            .unwrap();
    assert_eq!(again, inst);
}

#[tokio::test]
async fn deja_installe_aucune_requete() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200)).expect(0).mount(&server).await;
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join("jre-21").join(java_exe_rel());
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"x").unwrap();
    let p = pkg(&server, b"abc");
    let inst =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21))))
            .await
            .unwrap();
    assert_eq!(inst.java_exe, exe);
}

#[tokio::test]
async fn sha256_faux_rien_installe() {
    let server = MockServer::start().await;
    let data = jre_zip();
    serve(&server, data.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let mut p = pkg(&server, &data);
    p.sha256 = "0".repeat(64);
    let r =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21)))).await;
    assert!(matches!(r, Err(Error::Integrity { .. })));
    assert!(leftovers(root.path()).is_empty());
}

#[tokio::test]
async fn zip_slip_refuse() {
    let server = MockServer::start().await;
    let data = fake_zip(&[("../evil.txt", b"pwn"), ("jre/bin/java.exe", b"x")]);
    serve(&server, data.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let jroot = root.path().join("java");
    let p = pkg(&server, &data);
    let r = install_with(&p, &jroot, |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21)))).await;
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(!root.path().join("evil.txt").exists());
    assert!(leftovers(&jroot).is_empty());
}

#[tokio::test]
async fn annulation_nettoie() {
    let server = MockServer::start().await;
    let data = jre_zip();
    serve(&server, data.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let p = pkg(&server, &data);
    let r =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(true)), Arc::new(FakeProbe(Some(21)))).await;
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(leftovers(root.path()).is_empty());
}

#[tokio::test]
async fn annulation_pendant_telechargement() {
    let server = MockServer::start().await;
    let data = jre_zip();
    serve(&server, data.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let p = pkg(&server, &data);
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let r = install_with(
        &p,
        root.path(),
        move |_, _| c.store(true, Ordering::SeqCst),
        cancel,
        Arc::new(FakeProbe(Some(21))),
    )
    .await;
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(leftovers(root.path()).is_empty());
}

/// Un CDN qui accepte la connexion puis ne répond plus : l'annulation ne doit pas attendre les délais réseau.
#[tokio::test]
async fn annulation_pendant_reponse_muette() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let _mute = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = l.accept().await {
            held.push(s);
        }
    });
    let root = tempfile::tempdir().unwrap();
    let p = JrePackage {
        url: format!("http://{addr}/dl/jre.zip"),
        size: 10,
        sha256: "0".repeat(64),
        filename: "jre.zip".into(),
        major: 21,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        c.store(true, Ordering::SeqCst);
    });
    let t = std::time::Instant::now();
    let r = install_with(&p, root.path(), |_, _| {}, cancel, Arc::new(FakeProbe(Some(21)))).await;
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(t.elapsed() < std::time::Duration::from_secs(3), "annulation trop lente : {:?}", t.elapsed());
    assert!(leftovers(root.path()).is_empty());
}

#[tokio::test]
async fn telechargement_404_notfound() {
    let server = MockServer::start().await;
    let root = tempfile::tempdir().unwrap();
    let p = pkg(&server, b"abc");
    let r =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21)))).await;
    assert!(matches!(r, Err(Error::NotFound(_))));
    assert!(leftovers(root.path()).is_empty());
}

#[tokio::test]
async fn version_non_supportee_et_format_inconnu() {
    let root = tempfile::tempdir().unwrap();
    let mut p = JrePackage {
        url: "http://127.0.0.1:1/x".into(),
        size: 1,
        sha256: "0".repeat(64),
        filename: "jre.zip".into(),
        major: 11,
    };
    let r =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(11)))).await;
    assert!(matches!(r, Err(Error::Invalid(_))));
    p.major = 21;
    p.filename = "jre.7z".into();
    let r =
        install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21)))).await;
    assert!(matches!(r, Err(Error::Invalid(_))));
}
