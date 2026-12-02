use super::*;
use crate::types::{Instance, Manifest, ManifestFile};
use crate::types::{Loader, LoaderSpec};
use std::fs;
use std::path::Path;
use std::path::PathBuf;

const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn inst() -> Instance {
    Instance {
        id: "i1".into(),
        name: "Mon monde".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() },
        ram_mb: 4096,
        mod_count: 2,
        java_path: None,
        jvm_args: String::new(),
        wrapper: String::new(),
        art: None,
        pack: None,
    }
}

fn put(root: &Path, rel: &str, data: &[u8]) {
    let p: PathBuf = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

fn fake_game() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    put(r, "mods/b.jar", b"abc");
    put(r, "mods/a.jar", b"");
    put(r, "mods/readme.txt", b"x");
    put(r, "mods/.hidden.jar", b"x");
    put(r, "config/c.toml", b"k=1");
    put(r, "config/auth_token.json", b"secret");
    put(r, "resourcepacks/rp.zip", b"rp");
    put(r, "shaderpacks/s.zip", b"s");
    put(r, "kubejs/startup_scripts/items.js", b"s");
    put(r, "kubejs/assets/kubejs/textures/item/red_cell.png", b"p");
    put(r, "kubejs/exported/tags.json", b"x");
    put(r, "kubejs/probe/generated/x.d.ts", b"x");
    put(r, "defaultconfigs/ftb.snbt", b"d");
    put(r, "config/outil.exe", b"MZ");
    put(r, "saves/w/level.dat", b"x");
    put(r, "logs/latest.log", b"x");
    put(r, "crash-reports/c.txt", b"x");
    put(r, "screenshots/s.png", b"x");
    put(r, ".cubelink/state", b"x");
    put(r, "options.txt", b"x");
    put(r, "servers.dat", b"x");
    d
}

fn paths(m: &Manifest) -> Vec<&str> {
    m.files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn builds_manifest_of_fake_instance() {
    let d = fake_game();
    let m = build_manifest(&inst(), d.path(), &ManifestOptions::default()).unwrap();
    assert_eq!(m.name, "Mon monde");
    assert_eq!(m.minecraft, "1.21.1");
    assert_eq!(m.loader.version, "21.1.77");
    assert_eq!(m.java_major, 21);
    assert_eq!(paths(&m), ["mods/a.jar", "mods/b.jar"]);
    assert_eq!(m.files[1].sha256, ABC);
    assert_eq!(m.files[1].size, 3);
    assert_eq!(m.files[0].size, 0);
    validate_manifest(&m).unwrap();

    let opts = ManifestOptions {
        include_config: true,
        include_resourcepacks: true,
        include_shaderpacks: true,
        declared_java_major: Some(17),
    };
    let (m, rep) = build_manifest_with(&inst(), d.path(), &opts, &mut |_| {}).unwrap();
    assert_eq!(m.java_major, 17);
    assert_eq!(
        paths(&m),
        [
            "config/c.toml",
            "defaultconfigs/ftb.snbt",
            "kubejs/assets/kubejs/textures/item/red_cell.png",
            "kubejs/startup_scripts/items.js",
            "mods/a.jar",
            "mods/b.jar",
            "resourcepacks/rp.zip",
            "shaderpacks/s.zip"
        ]
    );
    assert!(rep.skipped.iter().any(|(p, _)| p == "config/auth_token.json"));
    assert!(rep.skipped.iter().any(|(p, _)| p == "mods/readme.txt"));
    assert!(rep.skipped.iter().any(|(p, why)| p == "config/outil.exe" && why.contains("exécutable")));
    validate_manifest(&m).unwrap();
}

#[test]
fn deterministic_and_progress() {
    let d = fake_game();
    let opts = ManifestOptions { include_config: true, ..Default::default() };
    let m1 = build_manifest(&inst(), d.path(), &opts).unwrap();
    let mut calls = 0;
    let (m2, _) = build_manifest_with(&inst(), d.path(), &opts, &mut |p| {
        if p.file_done {
            calls += 1;
        }
    })
    .unwrap();
    assert_eq!(m1, m2);
    assert_eq!(canonical_json(&m1), canonical_json(&m2));
    assert_eq!(manifest_hash(&m1), manifest_hash(&m2));
    assert_eq!(calls, m1.files.len());
}

#[test]
fn excludes_private_data_even_in_shared_dirs() {
    let d = fake_game();
    let opts = ManifestOptions {
        include_config: true,
        include_resourcepacks: true,
        include_shaderpacks: true,
        declared_java_major: None,
    };
    let m = build_manifest(&inst(), d.path(), &opts).unwrap();
    for f in &m.files {
        for bad in [
            "saves",
            "logs",
            "crash-reports",
            "screenshots",
            ".cubelink",
            "options.txt",
            "servers.dat",
            "token",
            ".hidden",
        ] {
            assert!(!f.path.contains(bad), "{} ne doit pas être partagé", f.path);
        }
    }
}

#[test]
fn fichiers_verrouilles_ne_bloquent_pas_le_manifeste() {
    let d = fake_game();
    put(d.path(), "config/controlify/profile-1.lock", b"");
    put(d.path(), "config/ok.toml", b"v=1");
    put(d.path(), "config/utilise.dat", b"verrouille par le jeu");
    // Verrou exclusif tenu pendant la construction (Windows : lecture refusée, erreur 33 ; ailleurs : lecture permise).
    let held = fs::File::open(d.path().join("config/utilise.dat")).unwrap();
    let locked = held.try_lock().is_ok();
    let opts = ManifestOptions { include_config: true, ..Default::default() };
    let (m, report) = build_manifest_with(&inst(), d.path(), &opts, &mut |_| {})
        .expect("un verrou ne doit pas faire échouer le manifeste");
    let p = paths(&m);
    assert!(p.contains(&"config/ok.toml") && p.contains(&"config/c.toml"), "{p:?}");
    assert!(!p.contains(&"config/controlify/profile-1.lock"), "{p:?}");
    assert!(
        report.skipped.iter().any(|(f, why)| f.ends_with("profile-1.lock") && why.contains("verrou")),
        "{:?}",
        report.skipped
    );
    if cfg!(windows) && locked {
        assert!(!p.contains(&"config/utilise.dat"), "{p:?}");
        assert!(report.skipped.iter().any(|(f, _)| f == "config/utilise.dat"), "{:?}", report.skipped);
    }
}

#[test]
fn outward_symlink_is_skipped() {
    let d = fake_game();
    let outside = tempfile::tempdir().unwrap();
    put(outside.path(), "evil.jar", b"evil");
    let link = d.path().join("mods/evil.jar");
    #[cfg(unix)]
    let res = std::os::unix::fs::symlink(outside.path().join("evil.jar"), &link);
    #[cfg(windows)]
    let res = std::os::windows::fs::symlink_file(outside.path().join("evil.jar"), &link);
    if res.is_err() {
        eprintln!("création de lien symbolique impossible : test ignoré");
        return;
    }
    let (m, rep) = build_manifest_with(&inst(), d.path(), &ManifestOptions::default(), &mut |_| {}).unwrap();
    assert_eq!(paths(&m), ["mods/a.jar", "mods/b.jar"]);
    assert!(rep.skipped.iter().any(|(p, why)| p == "mods/evil.jar" && why.contains("hors")));
}

fn mf(files: Vec<ManifestFile>) -> Manifest {
    Manifest { name: "n".into(), minecraft: "1.21.1".into(), loader: inst().loader, java_major: 21, files }
}

fn file(path: &str) -> ManifestFile {
    ManifestFile { path: path.into(), size: 1, sha256: ABC.into(), sha1: None, cf_fingerprint: None }
}

const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";

#[test]
fn sha1_computed_for_mod_jars_only_and_deterministic() {
    let d = fake_game();
    let opts = ManifestOptions { include_config: true, ..Default::default() };
    let m1 = build_manifest(&inst(), d.path(), &opts).unwrap();
    let m2 = build_manifest(&inst(), d.path(), &opts).unwrap();
    assert_eq!(m1, m2);
    let f = |p: &str| m1.files.iter().find(|x| x.path == p).unwrap();
    assert_eq!(f("mods/b.jar").sha1.as_deref(), Some(ABC_SHA1));
    assert_eq!(f("mods/a.jar").sha1.as_deref(), Some("da39a3ee5e6b4b0d3255bfef95601890afd80709"));
    assert!(m1.files.iter().filter(|x| !x.path.starts_with("mods/")).all(|x| x.sha1.is_none()));
    assert!(m1.files.iter().filter(|f| f.path.starts_with("config/")).all(|f| f.sha1.is_none()));
    // Empreinte CurseForge : même règle que le sha1 (jars de mods/ seulement), égale au calcul de référence.
    let cf = crate::providers::curseforge_api::murmur2_fingerprint;
    assert_eq!(f("mods/b.jar").cf_fingerprint, Some(cf(&std::fs::read(d.path().join("mods/b.jar")).unwrap())));
    assert_eq!(f("mods/a.jar").cf_fingerprint, Some(cf(b"")));
    assert!(m1.files.iter().filter(|x| !x.path.starts_with("mods/")).all(|x| x.cf_fingerprint.is_none()));
    validate_manifest(&m1).unwrap();
    let mut bad = file("config/c.toml");
    bad.cf_fingerprint = Some(1);
    assert!(validate_manifest(&mf(vec![bad])).is_err());
}

#[test]
fn sha1_validation_and_backward_compat() {
    // ancien manifeste JSON sans sha1 : valide
    let old = format!(
            "{{\"name\":\"n\",\"minecraft\":\"1.21.1\",\"loader\":{{\"loader\":\"neoforge\",\"version\":\"1\"}},\"java_major\":21,\"files\":[{{\"path\":\"mods/a.jar\",\"size\":1,\"sha256\":\"{ABC}\"}}]}}"
        );
    let m: Manifest = serde_json::from_str(&old).unwrap();
    assert!(m.files[0].sha1.is_none());
    validate_manifest(&m).unwrap();
    let with = |p: &str, s: &str| {
        let mut f = file(p);
        f.sha1 = Some(s.into());
        validate_manifest(&mf(vec![f]))
    };
    with("mods/a.jar", ABC_SHA1).unwrap();
    assert!(with("mods/a.jar", &ABC_SHA1.to_uppercase()).is_err());
    assert!(with("mods/a.jar", "abc").is_err());
    assert!(with("config/c.toml", ABC_SHA1).is_err());
}

#[test]
fn rejects_hostile_manifests() {
    validate_manifest(&mf(vec![file("mods/a.jar"), file("config/x/y.toml")])).unwrap();
    for p in [
        "../x",
        "C:\\x",
        "C:/x",
        "mods/../../x",
        "/etc/passwd",
        "mods\\a.jar",
        "mods/a\0.jar",
        "mods//a.jar",
        "saves/w/level.dat",
        "options.txt",
        "a.jar",
        "mods/CON",
        "mods/nul.txt",
        "mods/COM1.jar",
        "mods/aux",
        "mods/a.jar.",
        "mods/./a.jar",
        "",
        "mods/a:b.jar",
        "config/x.exe",
        "kubejs/run.BAT",
        "defaultconfigs/a.ps1",
        "config/sub/lib.dll",
        "resourcepacks/s.sh",
        "mods/a.exe",
    ] {
        assert!(validate_manifest(&mf(vec![file(p)])).is_err(), "{p:?} aurait dû être refusé");
    }
    assert!(validate_manifest(&mf(vec![file("mods/a.jar"), file("mods/a.jar")])).is_err());
    assert!(validate_manifest(&mf(vec![file("mods/a.jar"), file("mods/A.JAR")])).is_err());
    let mut f = file("mods/a.jar");
    f.sha256 = ABC.to_uppercase();
    assert!(validate_manifest(&mf(vec![f])).is_err());
    let mut f = file("mods/a.jar");
    f.sha256 = "abc".into();
    assert!(validate_manifest(&mf(vec![f])).is_err());
    let mut f = file("mods/a.jar");
    f.size = u64::MAX;
    assert!(validate_manifest(&mf(vec![f])).is_err());
    let many: Vec<_> = (0..=MAX_FILES).map(|i| file(&format!("mods/{i}.jar"))).collect();
    assert!(validate_manifest(&mf(many)).is_err());
    let mut m = mf(vec![]);
    m.java_major = 0;
    assert!(validate_manifest(&m).is_err());
}

#[test]
fn pack_pin_hash_ignore_nom_et_configs() {
    let base = mf(vec![file("mods/a.jar")]);
    let mut served = mf(vec![file("config/a.toml"), file("kubejs/x.js"), file("mods/a.jar")]);
    served.name = "Les copains".into();
    let mut bare = base.clone();
    bare.name = String::new();
    assert_eq!(pack_pin_hash(&served), manifest_hash(&bare));
    assert_eq!(pack_pin_hash(&base), pack_pin_hash(&served));
    assert_ne!(pack_pin_hash(&mf(vec![file("mods/b.jar")])), pack_pin_hash(&base));
}

#[test]
fn manifest_hash_fixed_vector() {
    let m = mf(vec![file("mods/a.jar")]);
    let expected_json = format!(
            "{{\"files\":[{{\"path\":\"mods/a.jar\",\"sha256\":\"{ABC}\",\"size\":1}}],\"java_major\":21,\"loader\":{{\"loader\":\"neoforge\",\"version\":\"21.1.77\"}},\"minecraft\":\"1.21.1\",\"name\":\"n\"}}"
        );
    assert_eq!(canonical_json(&m), expected_json);
    assert_eq!(manifest_hash(&m), "d495886a0d78b65ae0ecff6db3627e359a20b108a330b02c6800b445db51ccb6");
}

#[test]
fn manifest_hash_fixed_vector_with_sha1() {
    let mut f = file("mods/a.jar");
    f.sha1 = Some(ABC_SHA1.into());
    let m = mf(vec![f]);
    let expected_json = format!(
            "{{\"files\":[{{\"path\":\"mods/a.jar\",\"sha1\":\"{ABC_SHA1}\",\"sha256\":\"{ABC}\",\"size\":1}}],\"java_major\":21,\"loader\":{{\"loader\":\"neoforge\",\"version\":\"21.1.77\"}},\"minecraft\":\"1.21.1\",\"name\":\"n\"}}"
        );
    assert_eq!(canonical_json(&m), expected_json);
    assert_eq!(manifest_hash(&m), "fcd7784d3c4fd02591e4d30fffa6241a3492e7eccd1bad7c52e8abd81d78e121");
}
