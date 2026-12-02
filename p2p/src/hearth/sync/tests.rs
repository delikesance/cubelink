use super::publish::scan_world;
use super::*;

const GIB: u64 = 1024 * 1024 * 1024;

#[test]
fn une_version_annoncee_demesuree_est_refusee_avant_tout_telechargement() {
    // Une grande `total_size` ne coûte qu'une signature : 60 Gio contre 6 Gio avant (limite 3 × 6 + 2 = 20 Gio).
    let opts = FetchOptions { previous_total: Some(6 * GIB), ..FetchOptions::default() };
    assert!(check_incoming(20 * GIB, &opts).is_ok());
    assert!(matches!(check_incoming(20 * GIB + 1, &opts), Err(SyncError::Oversize { .. })));
    let msg = check_incoming(32 * GIB, &opts).unwrap_err().to_string();
    assert!(msg.contains("32,0 Go") && msg.contains("6,0 Go"), "{msg}");
    // Une confirmation lève la croissance, pas le plafond absolu.
    let confirmed = FetchOptions { confirmed: true, ..opts.clone() };
    assert!(check_incoming(60 * GIB, &confirmed).is_ok());
    assert!(matches!(check_incoming(DEFAULT_MAX_TOTAL + 1, &confirmed), Err(SyncError::TooLarge(_))));
    // Sans version précédente connue, pas de rapport à comparer.
    assert!(check_incoming(60 * GIB, &FetchOptions::default()).is_ok());
}

#[test]
fn l_espace_libre_est_verifie_et_jamais_contournable() {
    let opts = FetchOptions { free_bytes: Some(12 * GIB), confirmed: true, ..FetchOptions::default() };
    assert!(check_incoming(7 * GIB, &opts).is_ok(), "7 Go + 5 Go de réserve tiennent dans 12 Go");
    let err = check_incoming(7 * GIB + 1, &opts).unwrap_err();
    assert!(matches!(err, SyncError::NoSpace { free, .. } if free == 12 * GIB), "{err}");
    assert!(err.to_string().contains("12,0 Go"));
    // Un disque inconnu ne bloque pas.
    assert!(check_incoming(50 * GIB, &FetchOptions { confirmed: true, ..FetchOptions::default() }).is_ok());
    assert_eq!(human_size(3 * GIB / 2), "1,5 Go");
    assert_eq!(human_size(10 * 1024 * 1024), "10 Mo");
}

#[test]
fn world_paths_are_validated() {
    for ok in [
        "level.dat",
        "region/r.0.0.mca",
        "DIM-1/data/raids.dat",
        "playerdata/0123-abcd.dat",
        "datapacks/a b/pack.mcmeta",
    ] {
        assert!(check_world_path(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "/etc/passwd",
        "../level.dat",
        "region/../../x",
        "a\\b",
        "C:/x",
        "region//x",
        "CON",
        "region/nul.txt",
        "a/COM1.dat",
        "fin.",
        "fin /x",
        "a/b?c",
        "tool.exe",
        "mods/run.bat",
        "x\u{0}y",
    ] {
        assert!(check_world_path(bad).is_err(), "{bad:?} aurait dû être refusé");
    }
    assert!(check_world_path(&"a/".repeat(40)).is_err(), "trop profond");
    assert!(check_world_path(&"a".repeat(600)).is_err(), "trop long");
}

#[test]
fn names_reject_duplicates_even_by_case() {
    assert!(check_names(["a/b", "a/c"].into_iter()).is_ok());
    assert!(check_names(["a/b", "A/B"].into_iter()).is_err());
    assert!(check_names(["a/b", "a/b"].into_iter()).is_err());
}

#[test]
fn nfc_obligatoire_et_collision_nfc() {
    let compose = "region/caf\u{e9}.dat";
    let decompose = "region/cafe\u{301}.dat";
    assert!(check_world_path(compose).is_ok());
    assert!(check_world_path(decompose).is_err(), "NFD refusé");
    assert_eq!(collision_key(compose), collision_key(decompose));
    assert!(check_collisions(["region/caf\u{e9}.dat", "REGION/CAF\u{c9}.dat"].into_iter()).is_err());
}

#[test]
fn noms_reserves_et_caracteres_windows() {
    for bad in ["CON.txt", "a/nul", "a/Com1.x", "lpt9.dat", "a/b:c", "a/b*", "a/b<", "a/b|c", "a/\"b", "D:/x", "a/b."] {
        assert!(check_world_path(bad).is_err(), "{bad:?}");
    }
    assert!(check_world_path("a/COM0.dat").is_ok());
}

#[test]
fn collision_fichier_dossier() {
    assert!(check_names(["a", "a/b"].into_iter()).is_err());
    assert!(check_names(["a/b", "a"].into_iter()).is_err());
    assert!(check_names(["A", "a/b"].into_iter()).is_err());
    assert!(check_names(["a/b", "a/c", "ab"].into_iter()).is_ok());
}

#[test]
fn exclusions() {
    assert!(is_excluded("session.lock"));
    assert!(is_excluded("SESSION.LOCK"));
    assert!(is_excluded("level.dat.TMP"));
    assert!(!is_excluded("level.dat"));
    assert!(!is_excluded("tmp.dat"));
    assert!(is_excluded("level42.dat"));
    assert!(is_excluded("data/map_1.dat_new"));
    assert!(is_excluded("playerdata/123e4567-e89b-12d3-a456-426614174000-77.dat"));
    assert!(!is_excluded("playerdata/123e4567-e89b-12d3-a456-426614174000.dat"));
}

#[test]
fn scan_skips_locks_links_and_executables() {
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    std::fs::create_dir_all(w.join("region")).unwrap();
    std::fs::write(w.join("level.dat"), b"x").unwrap();
    std::fs::write(w.join("session.lock"), b"x").unwrap();
    std::fs::write(w.join("region/r.0.0.mca"), b"y").unwrap();
    std::fs::write(w.join("region/r.0.0.mca.tmp"), b"y").unwrap();
    std::fs::write(w.join("evil.exe"), b"y").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc", w.join("lien")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", w.join("lien.dat")).unwrap();
    }
    let s = scan_world(w).unwrap();
    let names: Vec<&str> = s.files.iter().map(|f| f.rel.as_str()).collect();
    assert_eq!(names, vec!["level.dat", "region/r.0.0.mca"]);
    assert_eq!(s.skipped_unsafe, vec!["evil.exe".to_string()]);
}

#[test]
fn scan_ecarte_les_temporaires_de_minecraft() {
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    let u = "123e4567-e89b-12d3-a456-426614174000";
    std::fs::create_dir_all(w.join("playerdata")).unwrap();
    std::fs::write(w.join("level.dat"), b"x").unwrap();
    std::fs::write(w.join("level42.dat"), b"x").unwrap();
    std::fs::write(w.join("map_1.dat_new"), b"x").unwrap();
    std::fs::write(w.join(format!("playerdata/{u}.dat")), b"x").unwrap();
    std::fs::write(w.join(format!("playerdata/{u}-1234.dat")), b"x").unwrap();
    let s = scan_world(w).unwrap();
    let mut names: Vec<String> = s.files.iter().map(|f| f.rel.clone()).collect();
    names.sort();
    assert_eq!(names, vec!["level.dat".to_string(), format!("playerdata/{u}.dat")]);
}

#[test]
fn scan_exclut_les_chemins_invalides_et_les_collisions_sans_echouer() {
    let d = tempfile::tempdir().unwrap();
    let w = d.path();
    std::fs::write(w.join("level.dat"), b"x").unwrap();
    // « é » décomposé (NFD) : non NFC.
    std::fs::write(w.join("e\u{301}.dat"), b"x").unwrap();
    std::fs::write(w.join("Data.txt"), b"x").unwrap();
    std::fs::write(w.join("data.txt"), b"x").unwrap();
    let s = scan_world(w).unwrap();
    assert!(s.files.iter().any(|f| f.rel == "level.dat"));
    assert!(s.skipped_unsafe.contains(&"e\u{301}.dat".to_string()), "{:?}", s.skipped_unsafe);
    assert_eq!(s.files.iter().filter(|f| f.rel.to_lowercase() == "data.txt").count(), 1);
    // Sous Windows et macOS (casse ignorée), « data.txt » écrase « Data.txt » : pas de collision.
    let same = std::fs::read_dir(w)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().to_lowercase() == "data.txt")
        .count();
    assert_eq!(s.skipped_unsafe.len(), if same == 2 { 2 } else { 1 }, "{:?}", s.skipped_unsafe);
}

#[test]
fn tag_names_roundtrip() {
    let g = GroupId([3; 16]);
    let h = Hash::new(b"x");
    assert_eq!(parse_tag(tag_name(&g, &h).as_bytes()), Some((g, h)));
    assert_eq!(parse_tag(b"autre/chose"), None);
    assert_eq!(parse_tag(b"hearth/zz/yy"), None);
}
