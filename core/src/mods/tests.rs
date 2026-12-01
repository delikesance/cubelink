use super::*;

fn setup() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let game = d.path().join("inst").join("minecraft");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    (d, game)
}

fn put(game: &Path, name: &str, body: &[u8]) {
    std::fs::write(game.join("mods").join(name), body).unwrap();
}

#[test]
fn list_filters_sorts_and_flags() {
    let (_d, g) = setup();
    put(&g, "b.jar", b"12");
    put(&g, "A.jar.disabled", b"1");
    put(&g, "notes.txt", b"x");
    put(&g, ".hidden.jar", b"x");
    std::fs::create_dir(g.join("mods").join("dir.jar")).unwrap();
    record_provenance(&g, &[("b.jar".into(), Provenance { source: "custom".into(), id: String::new() })]).unwrap();
    let l = list(&g).unwrap();
    assert_eq!(l.len(), 2);
    assert_eq!((l[0].file.as_str(), l[0].enabled, l[0].size, l[0].custom), ("A.jar.disabled", false, 1, false));
    assert_eq!((l[1].file.as_str(), l[1].enabled, l[1].custom), ("b.jar", true, true));
    assert!(list(&g.join("nope")).unwrap().is_empty());
}

#[test]
fn toggle_roundtrip_and_errors() {
    let (_d, g) = setup();
    put(&g, "a.jar", b"1");
    toggle(&g, "a.jar", false).unwrap();
    assert!(g.join("mods/a.jar.disabled").is_file() && !g.join("mods/a.jar").exists());
    toggle(&g, "a.jar.disabled", false).unwrap(); // déjà désactivé : sans effet
    toggle(&g, "a.jar.disabled", true).unwrap();
    assert!(g.join("mods/a.jar").is_file());
    assert!(matches!(toggle(&g, "zz.jar", true), Err(Error::NotFound(_))));
    put(&g, "a.jar.disabled", b"2"); // les deux existent
    assert!(toggle(&g, "a.jar", false).is_err());
    for bad in ["../a.jar", "a/b.jar", "a\\b.jar", "..", "", "x.txt", "C:a.jar", ".jar", "a.jar\0"] {
        assert!(toggle(&g, bad, true).is_err(), "{bad:?}");
    }
}

#[test]
fn remove_deletes_both_and_provenance() {
    let (_d, g) = setup();
    put(&g, "a.jar.disabled", b"1");
    record_provenance(&g, &[("a.jar".into(), Provenance { source: "modrinth".into(), id: "p".into() })]).unwrap();
    remove(&g, "a.jar.disabled").unwrap();
    assert!(list(&g).unwrap().is_empty());
    assert!(read_provenance(&g).is_empty());
    assert!(matches!(remove(&g, "a.jar"), Err(Error::NotFound(_))));
    assert!(remove(&g, "../x.jar").is_err());
}

#[test]
fn add_never_overwrites_and_marks_custom() {
    let (d, g) = setup();
    let src = d.path().join("MyMod.jar");
    std::fs::write(&src, b"abc").unwrap();
    let a = add(&g, &src).unwrap();
    assert_eq!((a.file.as_str(), a.enabled, a.size, a.custom), ("MyMod.jar", true, 3, true));
    std::fs::write(&src, b"abcd").unwrap();
    let b = add(&g, &src).unwrap();
    assert_eq!(b.file, "MyMod-1.jar");
    toggle(&g, "MyMod-1.jar", false).unwrap();
    assert_eq!(add(&g, &src).unwrap().file, "MyMod-2.jar");
    assert_eq!(std::fs::read(g.join("mods/MyMod.jar")).unwrap(), b"abc");
    let l = list(&g).unwrap();
    assert!(l.iter().all(|m| m.custom));
    assert_eq!(read_provenance(&g)["MyMod.jar"], Provenance { source: "custom".into(), id: String::new() });
    assert_eq!(std::fs::read_dir(g.join("mods")).unwrap().count(), 3, "aucun temporaire résiduel");
}

#[test]
fn add_rejects_bad_input() {
    let (d, g) = setup();
    let txt = d.path().join("a.txt");
    std::fs::write(&txt, b"x").unwrap();
    assert!(add(&g, &txt).is_err());
    let exe = d.path().join("a.jar.exe");
    std::fs::write(&exe, b"x").unwrap();
    assert!(add(&g, &exe).is_err());
    assert!(matches!(add(&g, &d.path().join("absent.jar")), Err(Error::NotFound(_))));
    let dir = d.path().join("d.jar");
    std::fs::create_dir(&dir).unwrap();
    assert!(add(&g, &dir).is_err());
    assert!(add(&g, Path::new("")).is_err());
}

#[test]
fn add_refuses_over_512_mib() {
    let (d, g) = setup();
    let big = d.path().join("big.jar");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(MAX_CUSTOM_BYTES + 1).unwrap(); // fichier creux
    drop(f);
    let e = add(&g, &big).unwrap_err();
    assert!(e.to_string().contains("512"), "{e}");
    assert!(list(&g).unwrap().is_empty());
}

#[test]
fn project_updates_remove_old_files() {
    let (_d, g) = setup();
    put(&g, "a-1.jar", b"1");
    put(&g, "a-2.jar", b"2");
    put(&g, "other.jar", b"3");
    let p = |id: &str| Provenance { source: "modrinth".into(), id: id.into() };
    record_provenance(&g, &[("a-1.jar".into(), p("A")), ("a-2.jar".into(), p("A")), ("other.jar".into(), p("B"))])
        .unwrap();
    remove_old_versions(&g, "modrinth", "A", &["a-2.jar".to_string()]).unwrap();
    let names: Vec<_> = list(&g).unwrap().into_iter().map(|m| m.file).collect();
    assert_eq!(names, vec!["a-2.jar", "other.jar"]);
    assert_eq!(files_of_project(&g, "modrinth", "A"), vec!["a-2.jar"]);
}

#[test]
fn pack_provenance_is_per_folder() {
    let (_d, g) = setup();
    std::fs::create_dir_all(g.join("shaderpacks/dossier.zip")).unwrap();
    for (d, n) in
        [("shaderpacks", "r5.1.zip"), ("shaderpacks", "r5.2.zip"), ("resourcepacks", "r5.1.zip"), ("mods", "a.jar")]
    {
        std::fs::create_dir_all(g.join(d)).unwrap();
        std::fs::write(g.join(d).join(n), b"x").unwrap();
    }
    let p = |id: &str| Provenance { source: "modrinth".into(), id: id.into() };
    record_provenance(
        &g,
        &[
            (provenance_key("shaderpacks", "r5.1.zip"), p("S")),
            (provenance_key("shaderpacks", "r5.2.zip"), p("S")),
            (provenance_key("shaderpacks", "dossier.zip"), p("S")),
            (provenance_key("resourcepacks", "r5.1.zip"), p("S")),
            (provenance_key("mods", "a.jar"), p("S")),
        ],
    )
    .unwrap();
    // Les clés de packs ne sont jamais prises pour des jars.
    assert_eq!(files_of_project(&g, "modrinth", "S"), vec!["a.jar"]);
    assert_eq!(files_of_project_in(&g, "shaderpacks", "modrinth", "S"), vec!["dossier.zip", "r5.1.zip", "r5.2.zip"]);
    assert_eq!(files_of_project_in(&g, "resourcepacks", "modrinth", "S"), vec!["r5.1.zip"]);
    remove_old_versions_in(&g, "shaderpacks", "modrinth", "S", &["r5.2.zip".to_string()]).unwrap();
    assert!(!g.join("shaderpacks/r5.1.zip").exists());
    assert!(g.join("shaderpacks/r5.2.zip").is_file());
    assert!(g.join("shaderpacks/dossier.zip").is_dir(), "un dossier n'est jamais supprimé");
    assert!(g.join("resourcepacks/r5.1.zip").is_file() && g.join("mods/a.jar").is_file());
    assert_eq!(files_of_project_in(&g, "shaderpacks", "modrinth", "S"), vec!["r5.2.zip"]);
    // Retirer les anciens mods ne touche pas aux packs.
    remove_old_versions(&g, "modrinth", "S", &[]).unwrap();
    assert!(!g.join("mods/a.jar").exists() && g.join("shaderpacks/r5.2.zip").is_file());
    assert_eq!(files_of_project_in(&g, "resourcepacks", "modrinth", "S"), vec!["r5.1.zip"]);
}

#[test]
fn name_validation() {
    for ok in ["a.jar", "My Mod [1.20]+x.jar", "a.jar.disabled", "x.zip"] {
        assert!(validate_file_name(ok).is_ok(), "{ok}");
    }
    for bad in ["a..jar", "a.exe", "run.bat.disabled", "a/b", ".h", "a:b.jar", "x\n.jar"] {
        assert!(validate_file_name(bad).is_err(), "{bad:?}");
    }
}
