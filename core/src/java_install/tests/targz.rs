use super::*;

/// `.tar.gz` à la Adoptium Linux : un dossier racine, `bin/java` exécutable, un lien dans `legal/`.
fn jre_tar_gz(extra: Option<(&str, &[u8])>) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut add = |name: &str, data: &[u8], mode: u32| {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        h.set_cksum();
        b.append_data(&mut h, name, data).unwrap();
    };
    add(&format!("jdk-21.0.5+11-jre/{}", java_exe_rel()), b"fake java", 0o755);
    add("jdk-21.0.5+11-jre/release", b"JAVA_VERSION=\"21\"", 0o644);
    if let Some((n, d)) = extra {
        add(n, d, 0o644);
    }
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    h.set_cksum();
    b.append_link(&mut h, "jdk-21.0.5+11-jre/legal/LICENSE", "../release").unwrap();
    b.into_inner().unwrap().finish().unwrap()
}

#[tokio::test]
async fn installe_un_tar_gz_linux() {
    let server = MockServer::start().await;
    let data = jre_tar_gz(None);
    Mock::given(method("GET"))
        .and(path("/dl/jre.tar.gz"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.clone()))
        .mount(&server)
        .await;
    let root = tempfile::tempdir().unwrap();
    let p = JrePackage {
        url: format!("{}/dl/jre.tar.gz", server.uri()),
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(&data)),
        filename: "OpenJDK21U-jre_x64_linux_hotspot_21.0.5_11.tar.gz".into(),
        major: 21,
    };
    let j = install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(Some(21))))
        .await
        .unwrap();
    assert_eq!(j.home, root.path().join("jre-21"));
    assert_eq!(std::fs::read(&j.java_exe).unwrap(), b"fake java");
    // Lien ignoré, pas suivi.
    assert!(!j.home.join("legal/LICENSE").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&j.java_exe).unwrap().permissions().mode() & 0o111, 0o111);
    }
    assert_eq!(leftovers(root.path()), vec!["jre-21".to_string()]);
}

#[test]
fn tar_gz_chemin_dangereux_refuse() {
    let dir = tempfile::tempdir().unwrap();
    // `tar::Builder` refuse d'écrire « .. » : on forge l'en-tête à la main.
    let mut raw = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut h = tar::Header::new_old();
    h.as_old_mut().name[..9].copy_from_slice(b"../evil.t");
    h.set_size(1);
    h.set_cksum();
    raw.append(&h, &b"x"[..]).unwrap();
    let data = raw.into_inner().unwrap().finish().unwrap();
    let a = dir.path().join("a.tar.gz");
    std::fs::write(&a, data).unwrap();
    let r = extract_tar_gz(&a, &dir.path().join("out"), &AtomicBool::new(false));
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(!dir.path().join("evil.t").exists());
    let _ = jre_tar_gz(Some(("x", b"")));
}

#[tokio::test]
async fn sonde_negative_retire_l_installation() {
    let server = MockServer::start().await;
    let data = jre_zip();
    serve(&server, data.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let p = pkg(&server, &data);
    let r = install_with(&p, root.path(), |_, _| {}, Arc::new(AtomicBool::new(false)), Arc::new(FakeProbe(None))).await;
    assert!(matches!(r, Err(Error::Invalid(_))));
    assert!(leftovers(root.path()).is_empty());
}

#[tokio::test]
async fn telechargement_du_jre_bloque_echoue_en_network() {
    let server = MockServer::start().await;
    let data = jre_zip();
    Mock::given(method("GET"))
        .and(path("/dl/jre.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.clone()).set_delay(Duration::from_secs(5)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("jre.part");
    let client = crate::http::builder_with(Duration::from_secs(5), Duration::from_millis(200)).build().unwrap();
    let t = std::time::Instant::now();
    let err = download(&client, &pkg(&server, &data), &part, &|_, _| {}, &AtomicBool::new(false)).await.unwrap_err();
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(matches!(&err, Error::Network(m) if m.contains("délai dépassé")), "{err:?}");
    assert!(!part.exists(), "pas de .part laissé par un téléchargement qui n'a rien reçu");
}
