use super::*;

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
}

#[test]
fn surcharge_ignoree_sans_le_drapeau() {
    for flag in [&[][..], &[("CUBELINK_TEST_MODE", "0")], &[("CUBELINK_TEST_MODE", "true")]] {
        let mut pairs: Vec<(&str, &str)> = flag.to_vec();
        pairs.extend([
            ("CUBELINK_AUTH_MS_URL", "http://127.0.0.1:1"),
            ("CUBELINK_DATA_DIR", "C:\\x"),
            ("CUBELINK_SKIP_JAVA_PROBE", "1"),
        ]);
        let h = Hooks::from_lookup(env(&pairs)).unwrap();
        assert!(!h.test_mode && h.auth_ms.is_none() && h.data_dir.is_none() && !h.skip_java_probe);
        assert!(h.warning().is_none() && h.active_urls().is_empty());
    }
}

#[test]
fn url_externe_refusee_meme_avec_le_drapeau() {
    for bad in [
        "https://login.microsoftonline.com",
        "http://127.0.0.1.evil.com",
        "http://evil.com/127.0.0.1",
        "http://user@127.0.0.1",
        "http://127.0.0.1@evil.com",
        "ftp://127.0.0.1",
        "127.0.0.1:80",
        "http://127.0.0.1:99999",
    ] {
        let pairs = [("CUBELINK_TEST_MODE", "1"), ("CUBELINK_MOJANG_META_URL", bad)];
        assert!(Hooks::from_lookup(env(&pairs)).is_err(), "{bad}");
    }
}

#[test]
fn surcharges_valides_en_mode_test() {
    let p: &[(&str, &str)] = &[
        ("CUBELINK_TEST_MODE", "1"),
        ("CUBELINK_AUTH_MS_URL", "http://127.0.0.1:5000/"),
        ("CUBELINK_MOJANG_META_URL", "http://localhost:6000"),
        ("CUBELINK_MODRINTH_API_URL", "http://127.0.0.1:7000"),
        ("CUBELINK_QUILT_META_URL", "http://127.0.0.1:7001"),
        ("CUBELINK_NEOFORGE_MAVEN_URL", "http://127.0.0.1:7002"),
        ("CUBELINK_FORGE_MAVEN_URL", "http://127.0.0.1:7003"),
        ("CUBELINK_JAVA_PATH", if cfg!(windows) { "C:\\fx\\fake-java.cmd" } else { "/fx/fake-java.cmd" }),
        ("CUBELINK_SKIP_JAVA_PROBE", "1"),
    ];
    let h = Hooks::from_lookup(env(p)).unwrap();
    assert_eq!(h.auth_ms.as_deref(), Some("http://127.0.0.1:5000"));
    assert_eq!(h.manifest_url().unwrap(), "http://localhost:6000/mc/game/version_manifest_v2.json");
    assert_eq!(h.resources_url().unwrap(), "http://localhost:6000/resources");
    assert_eq!(h.modrinth_base().unwrap(), "http://127.0.0.1:7000/v2");
    assert!(h.skip_java_probe && h.java_path.is_some());
    assert_eq!(h.quilt_meta.as_deref(), Some("http://127.0.0.1:7001"));
    assert_eq!(h.active_urls().len(), 6);
}

#[test]
fn surcharges_parcourir() {
    let p: &[(&str, &str)] = &[
        ("CUBELINK_TEST_MODE", "1"),
        ("CUBELINK_TEST_CF_API", "http://127.0.0.1:7100/"),
        ("CUBELINK_TEST_MODRINTH_API", "http://127.0.0.1:7101"),
        ("CUBELINK_MODRINTH_API_URL", "http://127.0.0.1:7999"),
    ];
    let h = Hooks::from_lookup(env(p)).unwrap();
    assert_eq!(h.cf_api.as_deref(), Some("http://127.0.0.1:7100"));
    assert_eq!(h.modrinth_base().unwrap(), "http://127.0.0.1:7101/v2");
    // Ignorées hors mode test, refusées si non loopback.
    let off: &[(&str, &str)] = &[("CUBELINK_TEST_CF_API", "http://127.0.0.1:7100")];
    assert!(Hooks::from_lookup(env(off)).unwrap().cf_api.is_none());
    let bad: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_TEST_CF_API", "https://api.curseforge.com")];
    assert!(Hooks::from_lookup(env(bad)).is_err());
    let bad: &[(&str, &str)] =
        &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_TEST_MODRINTH_API", "https://api.modrinth.com")];
    assert!(Hooks::from_lookup(env(bad)).is_err());
}

#[test]
fn java_invalide() {
    let p: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_JAVA_PATH", "C:\\Windows\\notepad.exe")];
    assert!(Hooks::from_lookup(env(p)).is_err());
    assert!(
        java_name_ok("fake-java.cmd", true) && !java_name_ok("fake-java.cmd", false) && java_name_ok("java.exe", false)
    );
}

#[test]
fn delai_d_inactivite_de_test() {
    let ok: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_TRANSFER_IDLE_SECS", "5")];
    assert_eq!(Hooks::from_lookup(env(ok)).unwrap().transfer_idle_secs, Some(5));
    for bad in ["0", "abc", "99999"] {
        let p = [("CUBELINK_TEST_MODE", "1"), ("CUBELINK_TRANSFER_IDLE_SECS", bad)];
        assert!(Hooks::from_lookup(env(&p)).is_err(), "{bad}");
    }
    let off: &[(&str, &str)] = &[("CUBELINK_TRANSFER_IDLE_SECS", "5")];
    assert_eq!(Hooks::from_lookup(env(off)).unwrap().transfer_idle_secs, None);
}

#[test]
fn ports_invalides() {
    for bad in [0, 80, 1023, 65536, 70000] {
        assert!(validate_world_port(bad).is_err(), "{bad}");
    }
    assert_eq!(validate_world_port(1024), Ok(1024));
    assert_eq!(validate_world_port(65535), Ok(65535));
}

#[test]
fn dossier_de_donnees_isole() {
    let p: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_DATA_DIR", "relatif/profil-a")];
    assert!(Hooks::from_lookup(env(p)).is_err(), "chemin relatif refusé");
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("A"), dir.path().join("B"));
    let (sa, _) = crate::state::test_support::test_state(&a);
    let (sb, _) = crate::state::test_support::test_state(&b);
    assert!(sa.paths.store.starts_with(&a) && sb.paths.store.starts_with(&b));
    assert_ne!(sa.paths.settings_file, sb.paths.settings_file);
    assert_eq!(sa.test_state_info().data_profile, "A");
}

#[test]
fn mode_test_affiche_l_avertissement() {
    let p: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_AUTH_MS_URL", "http://127.0.0.1:1")];
    let w = Hooks::from_lookup(env(p)).unwrap().warning().unwrap();
    assert!(w.contains("ATTENTION") && w.contains("mode test") && w.contains('1'));
}

#[test]
fn dossier_des_lanceurs_de_test_absolu_et_en_mode_test_seulement() {
    let abs = if cfg!(windows) { "C:\\tmp\\home" } else { "/tmp/home" };
    let ok: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_TEST_LAUNCHER_HOME", abs)];
    assert_eq!(Hooks::from_lookup(env(ok)).unwrap().launcher_home, Some(PathBuf::from(abs)));
    let rel: &[(&str, &str)] = &[("CUBELINK_TEST_MODE", "1"), ("CUBELINK_TEST_LAUNCHER_HOME", "relatif")];
    assert!(Hooks::from_lookup(env(rel)).is_err());
    let off: &[(&str, &str)] = &[("CUBELINK_TEST_LAUNCHER_HOME", abs)];
    assert_eq!(Hooks::from_lookup(env(off)).unwrap().launcher_home, None, "ignoré hors mode test");
}
