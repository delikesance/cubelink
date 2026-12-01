use super::*;
use std::io::Cursor;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct FakeProbe(Option<u32>);
impl JavaProbe for FakeProbe {
    fn probe(&self, _: &Path) -> Option<u32> {
        self.0
    }
}

fn fake_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn jre_zip() -> Vec<u8> {
    let exe = format!("jdk-21.0.5+11-jre/{}", java_exe_rel());
    fake_zip(&[(&exe, b"fake java"), ("jdk-21.0.5+11-jre/release", b"JAVA_VERSION=\"21\"")])
}

fn pkg(server: &MockServer, data: &[u8]) -> JrePackage {
    JrePackage {
        url: format!("{}/dl/jre.zip", server.uri()),
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
        filename: "jre.zip".into(),
        major: 21,
    }
}

async fn serve(server: &MockServer, data: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path("/dl/jre.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data))
        .mount(server)
        .await;
}

fn leftovers(root: &Path) -> Vec<String> {
    std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
}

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
