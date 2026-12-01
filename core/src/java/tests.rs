use super::*;

fn says(v: &'static str) -> impl FnOnce(&Path) -> Option<String> {
    move |_| Some(format!("openjdk version \"{v}\" 2024-01-01\nOpenJDK Runtime Environment"))
}

#[test]
fn java_choisi_a_la_main_compare_a_la_version_requise() {
    let j = Path::new("/x/java");
    // 17 pour 21 : refusé ; 21 pour 21 : accepté ; 21 pour 17 : accepté (>= 17) ; 16 -> 17 accepté.
    assert_eq!(check_configured_with(j, 21, says("17.0.9")), ConfiguredJava::Mismatch { found: 17 });
    assert_eq!(check_configured_with(j, 21, says("21.0.2")), ConfiguredJava::Fits);
    assert_eq!(check_configured_with(j, 17, says("21.0.2")), ConfiguredJava::Fits);
    assert_eq!(check_configured_with(j, 16, says("17.0.9")), ConfiguredJava::Fits);
    // En dessous de 16 on exige la version exacte (1.12.2 Forge : Java 8 seulement).
    assert_eq!(check_configured_with(j, 8, says("21.0.2")), ConfiguredJava::Mismatch { found: 21 });
    assert_eq!(check_configured_with(j, 8, says("1.8.0_392")), ConfiguredJava::Fits);
    assert_eq!(check_configured_with(j, 21, says("1.8.0_392")), ConfiguredJava::Mismatch { found: 8 });
    // Sortie illisible ou exécution impossible : on ne juge pas.
    assert_eq!(check_configured_with(j, 21, |_| Some("n'importe quoi".into())), ConfiguredJava::Unprobeable);
    assert_eq!(check_configured_with(j, 21, |_| None), ConfiguredJava::Unprobeable);
}

fn fake_jre(root: &Path, name: &str, release: Option<&str>, macos: bool) -> PathBuf {
    let dir = root.join(name);
    let home = if macos { dir.join("Contents").join("Home") } else { dir.clone() };
    fs::create_dir_all(home.join("bin")).unwrap();
    fs::write(home.join("bin").join("java"), b"").unwrap();
    if let Some(r) = release {
        fs::write(home.join("release"), r).unwrap();
    }
    dir
}

#[test]
fn version_table() {
    let r = |v, d| required_java_major(v, d);
    assert_eq!(r("1.8.9", None), 8);
    assert_eq!(r("1.12.2", None), 8);
    assert_eq!(r("1.16.5", None), 8);
    assert_eq!(r("1.17.1", None), 16);
    assert_eq!(r("1.18", None), 17);
    assert_eq!(r("1.20.4", None), 17);
    assert_eq!(r("1.20.5", None), 21);
    assert_eq!(r("1.20.6", None), 21);
    assert_eq!(r("1.21.1", None), 21);
    assert_eq!(r("1.21", None), 21);
    assert_eq!(r("24w14a", None), 21);
    assert_eq!(r("", None), 21);
    assert_eq!(r("1.16.5-rc1", None), 8);
    assert_eq!(r("1.12.2", Some(17)), 17);
    assert_eq!(r("1.21", Some(0)), 21);
}

#[test]
fn java_major_parsing() {
    assert_eq!(parse_java_major("21.0.2"), Some(21));
    assert_eq!(parse_java_major("1.8.0_392"), Some(8));
    assert_eq!(parse_java_major("17"), Some(17));
    assert_eq!(parse_java_major("17-ea"), Some(17));
    assert_eq!(parse_java_major("garbage"), None);
    assert_eq!(parse_java_major(""), None);
}

#[test]
fn finds_java_8_17_21_and_macos() {
    let t = tempfile::tempdir().unwrap();
    fake_jre(t.path(), "jre8", Some("JAVA_VERSION=\"1.8.0_392\"\n"), false);
    fake_jre(t.path(), "jdk17", Some("JAVA_VERSION=\"17.0.9\"\nIMPLEMENTOR=\"Eclipse Adoptium\"\n"), false);
    fake_jre(t.path(), "jdk21.jdk", Some("JAVA_VERSION=\"21.0.2\"\n"), true);
    let found = find_installed(&[t.path().to_path_buf()]);
    let mut majors: Vec<u32> = found.iter().map(|i| i.major).collect();
    majors.sort();
    assert_eq!(majors, vec![8, 17, 21]);
    let j17 = found.iter().find(|i| i.major == 17).unwrap();
    assert_eq!(j17.vendor.as_deref(), Some("Eclipse Adoptium"));
    assert!(found.iter().find(|i| i.major == 21).unwrap().path.ends_with("java"));
}

#[test]
fn dir_itself_is_a_jre_and_empty_dir() {
    let t = tempfile::tempdir().unwrap();
    let jre = fake_jre(t.path(), "direct", Some("JAVA_VERSION=\"21.0.1\"\n"), false);
    assert_eq!(find_installed(&[jre]).len(), 1);
    let empty = tempfile::tempdir().unwrap();
    assert!(find_installed(&[empty.path().to_path_buf()]).is_empty());
    assert!(find_installed(&[empty.path().join("absent")]).is_empty());
}

#[test]
fn missing_or_corrupt_release_ignored() {
    let t = tempfile::tempdir().unwrap();
    fake_jre(t.path(), "norelease", None, false);
    fake_jre(t.path(), "corrupt", Some("\u{0}\u{1}not a release"), false);
    fake_jre(t.path(), "badver", Some("JAVA_VERSION=\"abc\"\n"), false);
    fs::create_dir_all(t.path().join("nobin")).unwrap();
    fs::write(t.path().join("nobin").join("release"), "JAVA_VERSION=\"21\"\n").unwrap();
    assert!(find_installed(&[t.path().to_path_buf()]).is_empty());
}

fn inst(major: u32) -> JavaInstall {
    JavaInstall { path: PathBuf::from(format!("j{major}")), major, vendor: None, arch: None }
}

#[test]
fn selection_rules() {
    let all = vec![inst(8), inst(17), inst(21)];
    assert_eq!(select_for(17, &all).unwrap().major, 17);
    assert_eq!(select_for(8, &all).unwrap().major, 8);
    assert_eq!(select_for(17, &[inst(21), inst(25)]).unwrap().major, 21);
    assert!(select_for(8, &[inst(17), inst(21)]).is_none());
    assert!(select_for(21, &[inst(17), inst(8)]).is_none());
    assert_eq!(select_for(16, &[inst(8), inst(17)]).unwrap().major, 17);
    assert!(select_for(21, &[]).is_none());
}

fn inst_arch(major: u32, name: &str, arch: Option<&str>) -> JavaInstall {
    JavaInstall { path: PathBuf::from(name), major, vendor: None, arch: arch.map(str::to_string) }
}

#[test]
fn arch_32_bits_reconnue() {
    for a in ["x86", "i386", "i486", "i586", "i686", "arm", "aarch32", "X86", "\"i586\""] {
        assert!(is_32bit_arch(a), "{a}");
    }
    for a in ["amd64", "x86_64", "aarch64", "arm64", "", "riscv64", "inconnu"] {
        assert!(!is_32bit_arch(a), "{a}");
    }
}

#[test]
fn release_os_arch_est_lu() {
    let t = tempfile::tempdir().unwrap();
    fake_jre(t.path(), "a", Some("JAVA_VERSION=\"1.8.0_401\"\nOS_ARCH=\"I586\"\n"), false);
    fake_jre(t.path(), "b", Some("JAVA_VERSION=\"17.0.9\"\nOS_ARCH=\"amd64\"\n"), false);
    fake_jre(t.path(), "c", Some("JAVA_VERSION=\"21.0.2\"\n"), false);
    let found = find_installed(&[t.path().to_path_buf()]);
    let arch = |m| found.iter().find(|i| i.major == m).unwrap().arch.clone();
    assert_eq!(arch(8).as_deref(), Some("i586"));
    assert_eq!(arch(17).as_deref(), Some("amd64"));
    assert_eq!(arch(21), None);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn java_32_bits_ecarte_sur_hote_64_bits() {
    let t = tempfile::tempdir().unwrap();
    fake_jre(t.path(), "jre8-x86", Some("JAVA_VERSION=\"1.8.0_401\"\nOS_ARCH=\"i586\"\n"), false);
    // Un seul Java 8, en 32 bits : rien de sélectionnable, l'appelant installe le JRE Adoptium.
    let found = find_installed(&[t.path().to_path_buf()]);
    assert_eq!(found.len(), 1);
    assert!(select_for(8, &found).is_none());

    // Avec un Java 8 64 bits à côté : lui seul est choisi, quel que soit l'ordre.
    fake_jre(t.path(), "jre8-x64", Some("JAVA_VERSION=\"1.8.0_401\"\nOS_ARCH=\"amd64\"\n"), false);
    let mut found = find_installed(&[t.path().to_path_buf()]);
    for _ in 0..2 {
        let sel = select_for(8, &found).unwrap();
        assert!(sel.path.to_string_lossy().contains("jre8-x64"));
        found.reverse();
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn java_32_bits_ne_sert_pas_de_repli() {
    // 17 en 32 bits ne remplace pas le Java 16 demandé ; un 21 64 bits reste admis.
    let x86_17 = inst_arch(17, "j17-x86", Some("x86"));
    assert!(select_for(16, std::slice::from_ref(&x86_17)).is_none());
    assert!(select_for(17, std::slice::from_ref(&x86_17)).is_none());
    let all = [x86_17, inst_arch(21, "j21", Some("x86_64"))];
    assert_eq!(select_for(17, &all).unwrap().major, 21);
    assert_eq!(select_for(16, &all).unwrap().major, 21);
}

#[test]
fn java_64_bits_ou_arch_inconnue_accepte() {
    for a in [Some("amd64"), Some("x86_64"), Some("aarch64"), None] {
        let i = inst_arch(8, "j8", a);
        assert!(i.usable_on_host(), "{a:?}");
        assert!(select_for(8, std::slice::from_ref(&i)).is_some());
    }
}

#[test]
fn probe_injectable() {
    let out = "openjdk version \"21.0.2\" 2024-01-16\nOpenJDK Runtime".to_string();
    let r = probe_with(Path::new("java"), |_| Some(out)).unwrap();
    assert_eq!(r.major, 21);
    assert!(probe_with(Path::new("java"), |_| None).is_none());
    assert!(probe_with(Path::new("java"), |_| Some("nope".into())).is_none());
    let old = probe_with(Path::new("java"), |_| Some("java version \"1.8.0_392\"".into()));
    assert_eq!(old.unwrap().major, 8);
}

#[cfg(unix)]
#[test]
fn path_java_resolves_links_to_home() {
    let tmp = std::env::temp_dir().join(format!("cubelink-pathjava-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("jdk/bin")).unwrap();
    fs::create_dir_all(tmp.join("sw/bin")).unwrap();
    fs::write(tmp.join("jdk/bin/java"), "").unwrap();
    std::os::unix::fs::symlink(tmp.join("jdk/bin/java"), tmp.join("sw/bin/java")).unwrap();
    let homes = path_java_homes(Some(tmp.join("sw/bin").as_os_str()));
    assert_eq!(homes, [fs::canonicalize(tmp.join("jdk")).unwrap()]);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn default_dirs_include_launcher_dir() {
    let d = default_search_dirs(Path::new("/x/runtimes"));
    assert_eq!(d[0], PathBuf::from("/x/runtimes"));
    assert!(d.contains(&PathBuf::from("/usr/lib/jvm")));
}
