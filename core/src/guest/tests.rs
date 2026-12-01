use super::*;
use crate::store::hash::sha256_file;
use crate::store::index::object_rel_path;
use crate::store::link::same_file;
use crate::types::{Loader, ManifestFile};

struct Env {
    _t: tempfile::TempDir,
    store: InstanceStore,
    root: PathBuf,
    index: StoreIndex,
}

fn env() -> Env {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    let index = StoreIndex::open(t.path().join("index.db")).unwrap();
    Env { store: InstanceStore::new(t.path().join("instances")), root, index, _t: t }
}

fn cache(e: &Env, data: &[u8]) -> ManifestFile {
    let tmp = e.root.join("tmp.bin");
    fs::write(&tmp, data).unwrap();
    let sha = sha256_file(&tmp).unwrap();
    let rel = object_rel_path(&sha).unwrap();
    let dst = e.root.join(&rel);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::rename(&tmp, &dst).unwrap();
    e.index.insert(&sha, &rel, data.len() as u64).unwrap();
    ManifestFile { path: String::new(), size: data.len() as u64, sha256: sha, sha1: None, cf_fingerprint: None }
}

fn mf(e: &Env, items: &[(&str, &[u8])]) -> Manifest {
    let files = items.iter().map(|(p, d)| ManifestFile { path: p.to_string(), ..cache(e, d) }).collect();
    Manifest {
        name: "Create: Aero".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() },
        java_major: 21,
        files,
    }
}

fn snapshot(p: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, p: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for en in fs::read_dir(p).unwrap().flatten() {
            let path = en.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.push((path.strip_prefix(base).unwrap().to_string_lossy().into(), fs::read(&path).unwrap()));
            }
        }
    }
    let mut v = Vec::new();
    walk(p, p, &mut v);
    v.sort();
    v
}

#[test]
fn create_and_install_hardlink() {
    let e = env();
    let m = mf(&e, &[("mods/a.jar", b"aaa"), ("config/x.toml", b"x=1")]);
    let g = create_guest_instance(&e.store, &m, "Alice", &e.root, &e.index).unwrap();
    assert_eq!(g.name, "Create Aero (invité)");
    assert_eq!(e.store.kind(&g.id).unwrap(), InstanceKind::Guest);
    install_manifest_files(&e.store, &g, &m, &e.root, &e.index).unwrap();
    let gd = e.store.game_dir(&g.id).unwrap();
    assert_eq!(fs::read(gd.join("mods/a.jar")).unwrap(), b"aaa");
    let obj = e.root.join(object_rel_path(&m.files[0].sha256).unwrap());
    assert!(same_file(&obj, &gd.join("mods/a.jar")));
    // Config copiée, pas liée : la réécrire en place ne touche pas l'objet du cache.
    let cfg_obj = e.root.join(object_rel_path(&m.files[1].sha256).unwrap());
    assert!(!same_file(&cfg_obj, &gd.join("config/x.toml")));
    fs::write(gd.join("config/x.toml"), b"x=2").unwrap();
    assert_eq!(fs::read(&cfg_obj).unwrap(), b"x=1");
    assert!(!gd.join("options.txt").exists() && !gd.join("saves").exists());
    assert_eq!(e.index.get(&m.files[0].sha256).unwrap().unwrap().refs, 1);
    let p = plan(&m);
    assert_eq!((p.java_major, p.minecraft.as_str()), (21, "1.21.1"));
}

#[test]
fn host_instance_untouched_and_no_name_collision() {
    let e = env();
    let m = mf(&e, &[("mods/a.jar", b"aaa")]);
    let own = e.store.create("Create Aero (invité)", "1.21.1", m.loader.clone(), 4096).unwrap();
    let gd = e.store.game_dir(&own.id).unwrap();
    fs::write(gd.join("options.txt"), "fov:90").unwrap();
    fs::create_dir_all(gd.join("saves/w")).unwrap();
    fs::write(gd.join("saves/w/level.dat"), "L").unwrap();
    let own_dir = e.store.root().join(&own.id);
    let before = snapshot(&own_dir);
    let g = create_guest_instance(&e.store, &m, "H", &e.root, &e.index).unwrap();
    assert_ne!(g.name, own.name);
    install_manifest_files(&e.store, &g, &m, &e.root, &e.index).unwrap();
    assert_eq!(snapshot(&own_dir), before);
    assert_eq!(e.store.kind(&own.id).unwrap(), InstanceKind::Own);
}

#[test]
fn hostile_manifest_rejected() {
    let e = env();
    let ok = mf(&e, &[("mods/a.jar", b"aaa")]);
    let g = create_guest_instance(&e.store, &ok, "H", &e.root, &e.index).unwrap();
    for bad in ["../evil.jar", "mods/../../x", "options.txt", "saves/w/level.dat", "/etc/passwd", "C:/x.jar"] {
        let mut m = ok.clone();
        m.files[0].path = bad.into();
        assert!(install_manifest_files(&e.store, &g, &m, &e.root, &e.index).is_err(), "{bad}");
        assert!(create_guest_instance(&e.store, &m, "H", &e.root, &e.index).is_err(), "{bad}");
    }
    assert!(!e.store.game_dir(&g.id).unwrap().join("mods/a.jar").exists());
}

#[test]
fn missing_object_rolls_back() {
    let e = env();
    let mut m = mf(&e, &[("mods/a.jar", b"aaa"), ("mods/b.jar", b"bbb")]);
    // b.jar : indexé mais absent du disque.
    fs::remove_file(e.root.join(object_rel_path(&m.files[1].sha256).unwrap())).unwrap();
    let g = create_guest_instance(&e.store, &m, "H", &e.root, &e.index).unwrap();
    let err = install_manifest_files(&e.store, &g, &m, &e.root, &e.index).unwrap_err();
    assert!(matches!(err, Error::NotFound(ref s) if s.contains("mods/b.jar")), "{err}");
    let gd = e.store.game_dir(&g.id).unwrap();
    assert!(!gd.join("mods/a.jar").exists());
    assert_eq!(e.index.get(&m.files[0].sha256).unwrap().unwrap().refs, 0);
    // Hash inconnu de l'index.
    m.files[1].sha256 = "1".repeat(64);
    assert!(matches!(install_manifest_files(&e.store, &g, &m, &e.root, &e.index), Err(Error::NotFound(_))));
    assert!(!gd.join("mods/a.jar").exists());
}

#[test]
fn symlink_escape_refused_and_rolled_back() {
    let e = env();
    let m = mf(&e, &[("mods/a.jar", b"aaa"), ("config/x.toml", b"x")]);
    let g = create_guest_instance(&e.store, &m, "H", &e.root, &e.index).unwrap();
    let gd = e.store.game_dir(&g.id).unwrap();
    let outside = e.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    #[cfg(unix)]
    let ok = std::os::unix::fs::symlink(&outside, gd.join("config")).is_ok();
    #[cfg(windows)]
    let ok = std::os::windows::fs::symlink_dir(&outside, gd.join("config")).is_ok();
    if !ok {
        return; // pas le droit de créer des liens symboliques
    }
    assert!(install_manifest_files(&e.store, &g, &m, &e.root, &e.index).is_err());
    assert!(!outside.join("x.toml").exists());
    assert!(!gd.join("mods/a.jar").exists());
    assert_eq!(e.index.get(&m.files[0].sha256).unwrap().unwrap().refs, 0);
}

#[test]
fn remove_refused_for_own_and_releases_refs() {
    let e = env();
    let m = mf(&e, &[("mods/a.jar", b"aaa")]);
    let own = e.store.create("Mien", "1.21.1", m.loader.clone(), 4096).unwrap();
    assert!(matches!(remove_guest_instance(&e.store, &own.id, &e.index), Err(Error::Invalid(_))));
    assert!(e.store.get(&own.id).is_ok());
    let g = create_guest_instance(&e.store, &m, "H", &e.root, &e.index).unwrap();
    install_manifest_files(&e.store, &g, &m, &e.root, &e.index).unwrap();
    assert_eq!(e.index.get(&m.files[0].sha256).unwrap().unwrap().refs, 1);
    remove_guest_instance(&e.store, &g.id, &e.index).unwrap();
    assert_eq!(e.index.get(&m.files[0].sha256).unwrap().unwrap().refs, 0);
    assert!(e.store.get(&g.id).is_err());
    assert!(e.root.join(object_rel_path(&m.files[0].sha256).unwrap()).exists());
}

#[test]
fn two_guests_share_cache() {
    let e = env();
    let m = mf(&e, &[("mods/a.jar", b"aaa")]);
    let g1 = create_guest_instance(&e.store, &m, "H", &e.root, &e.index).unwrap();
    let g2 = create_guest_instance(&e.store, &m, "H", &e.root, &e.index).unwrap();
    assert_ne!(g1.name, g2.name);
    install_manifest_files(&e.store, &g1, &m, &e.root, &e.index).unwrap();
    install_manifest_files(&e.store, &g2, &m, &e.root, &e.index).unwrap();
    let sha = &m.files[0].sha256;
    assert_eq!(e.index.get(sha).unwrap().unwrap().refs, 2);
    let a = e.store.game_dir(&g1.id).unwrap().join("mods/a.jar");
    let b = e.store.game_dir(&g2.id).unwrap().join("mods/a.jar");
    assert!(same_file(&a, &b));
    remove_guest_instance(&e.store, &g1.id, &e.index).unwrap();
    assert_eq!(e.index.get(sha).unwrap().unwrap().refs, 1);
}
