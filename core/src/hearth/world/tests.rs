use super::*;
use std::time::Duration;

fn write(root: &Path, rel: &str, data: &[u8]) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

fn sample_world(root: &Path) {
    write(root, "level.dat", b"level");
    write(root, "session.lock", b"lock");
    write(root, "region/r.0.0.mca", b"region-data");
    write(root, "playerdata/abc.dat", b"player");
    write(root, "data/raids.dat.tmp", b"tmp");
}

#[test]
fn world_detection() {
    let t = tempfile::tempdir().unwrap();
    assert!(!is_world_dir(t.path()));
    write(t.path(), "level.dat", b"x");
    assert!(is_world_dir(t.path()));
    assert!(!is_world_dir(&t.path().join("level.dat")));
}

#[test]
fn exclusions() {
    assert!(is_excluded("session.lock"));
    assert!(is_excluded("dim/session.lock"));
    assert!(is_excluded("SESSION.LOCK"));
    assert!(is_excluded("data/x.tmp"));
    assert!(!is_excluded("region/r.0.0.mca"));
    assert!(!is_excluded("level.dat_old"));
}

#[test]
fn exclusions_des_temporaires_de_minecraft() {
    const U: &str = "123e4567-e89b-12d3-a456-426614174000";
    // Exclus : `*.dat_new`, `level<chiffres>.dat`, `<uuid>-<chiffres>.dat`.
    assert!(is_excluded("region/x.dat_new"));
    assert!(is_excluded("level.dat_new"));
    assert!(is_excluded("level1234.dat"));
    assert!(is_excluded("LEVEL9.DAT"));
    assert!(is_excluded(&format!("playerdata/{U}-0042.dat")));
    assert!(is_excluded(&format!("advancements\\{}-7.dat", U.to_uppercase())));
    // Gardés : les vrais fichiers du monde et les noms voisins.
    assert!(!is_excluded("level.dat"));
    assert!(!is_excluded("level.dat_old"));
    assert!(!is_excluded("levelx.dat"));
    assert!(!is_excluded("level1a.dat"));
    assert!(!is_excluded("data/levelx.dat"));
    assert!(!is_excluded(&format!("playerdata/{U}.dat")));
    assert!(!is_excluded(&format!("playerdata/{U}.dat_old")));
    assert!(!is_excluded(&format!("playerdata/{U}-.dat")));
    assert!(!is_excluded(&format!("playerdata/{U}-12a.dat")));
    assert!(!is_excluded("playerdata/uuid-123.dat"));
    assert!(!is_excluded("level.dat_new_x"));
    assert!(!is_excluded("region/r.0.0.mca"));
}

#[test]
fn copy_ecarte_les_temporaires_de_minecraft_et_garde_level_dat() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("saves").join("Monde");
    sample_world(&src);
    let u = "123e4567-e89b-12d3-a456-426614174000";
    write(&src, "level42.dat", b"tmp");
    write(&src, "data/map_1.dat_new", b"tmp");
    write(&src, &format!("playerdata/{u}-99.dat"), b"tmp");
    write(&src, &format!("playerdata/{u}.dat"), b"player");
    write(&src, "level.dat_old", b"old");
    let dst = t.path().join("hearth").join("world");
    copy_world(&src, &dst).unwrap();
    assert!(dst.join("level.dat").is_file());
    assert!(dst.join("level.dat_old").is_file());
    assert!(dst.join(format!("playerdata/{u}.dat")).is_file());
    assert!(!dst.join("level42.dat").exists());
    assert!(!dst.join("data/map_1.dat_new").exists());
    assert!(!dst.join(format!("playerdata/{u}-99.dat")).exists());
}

#[test]
fn copy_skips_lock_and_tmp() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("saves").join("Monde");
    sample_world(&src);
    let dst = t.path().join("hearth").join("world");
    let r = copy_world(&src, &dst).unwrap();
    assert_eq!(r.files, 3);
    assert_eq!(r.bytes, (5 + 11 + 6) as u64);
    assert!(dst.join("level.dat").is_file());
    assert!(dst.join("region/r.0.0.mca").is_file());
    assert!(!dst.join("session.lock").exists());
    assert!(!dst.join("data/raids.dat.tmp").exists());
    assert!(!t.path().join("hearth").join("world.copie").exists());
    // La source n'est pas touchée.
    assert!(src.join("session.lock").is_file());
}

#[test]
fn copy_refuses_existing_world_and_non_world() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("src");
    sample_world(&src);
    let dst = t.path().join("dst");
    write(&dst, "autre.txt", b"x");
    assert!(matches!(copy_world(&src, &dst), Err(Error::Invalid(_))));
    assert!(dst.join("autre.txt").is_file());
    let not_world = t.path().join("vide");
    fs::create_dir_all(&not_world).unwrap();
    assert!(matches!(copy_world(&not_world, &t.path().join("d2")), Err(Error::Invalid(_))));
    // Destination vide existante : acceptée.
    let empty = t.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    copy_world(&src, &empty).unwrap();
    assert!(empty.join("level.dat").is_file());
    // Destination dans la source : refusée.
    assert!(copy_world(&src, &src.join("sous")).is_err());
}

#[test]
fn instance_saves_listing_and_names() {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "saves/Alpha/level.dat", b"a");
    write(t.path(), "saves/Beta/level.dat", b"b");
    write(t.path(), "saves/Pas un monde/readme.txt", b"c");
    write(t.path(), "saves/fichier.txt", b"d");
    assert_eq!(list_instance_saves(t.path()).unwrap(), vec!["Alpha".to_string(), "Beta".to_string()]);
    assert!(list_instance_saves(&t.path().join("absent")).unwrap().is_empty());
    let dst = t.path().join("g").join("world");
    copy_instance_save(t.path(), "Alpha", &dst).unwrap();
    assert!(dst.join("level.dat").is_file());
    for bad in ["", "..", ".", "a/b", "a\\b", "../x", " Alpha", "C:x"] {
        assert!(matches!(copy_instance_save(t.path(), bad, &t.path().join("z")), Err(Error::Invalid(_))), "{bad:?}");
    }
    assert!(matches!(copy_instance_save(t.path(), "Absent", &t.path().join("z")), Err(Error::NotFound(_))));
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed() {
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("src");
    sample_world(&src);
    let outside = t.path().join("secret.txt");
    fs::write(&outside, b"secret").unwrap();
    std::os::unix::fs::symlink(&outside, src.join("lien.txt")).unwrap();
    std::os::unix::fs::symlink(t.path(), src.join("boucle")).unwrap();
    let dst = t.path().join("dst");
    copy_world(&src, &dst).unwrap();
    assert!(!dst.join("lien.txt").exists());
    assert!(!dst.join("boucle").exists());
    let snap = Snapshot::capture(&src).unwrap();
    assert!(!snap.files.contains_key("lien.txt"));
}

/// Recule la date d'un fichier pour sortir de la fenêtre « récent » sans attendre.
fn age(path: &Path, secs: u64) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(secs)).unwrap();
}

#[test]
fn snapshot_and_diff() {
    let t = tempfile::tempdir().unwrap();
    let w = t.path();
    sample_world(w);
    for f in ["level.dat", "region/r.0.0.mca", "playerdata/abc.dat"] {
        age(&w.join(f), 3600);
    }
    let snap = Snapshot::capture(w).unwrap();
    assert_eq!(snap.files.len(), 3);
    assert!(!snap.files.contains_key("session.lock"));
    assert_eq!(snap.total_size(), 22);
    assert_eq!(snap.files["level.dat"].sha256.len(), 64);

    // Rien n'a changé.
    let (d, snap2) = changed_since(&snap, w).unwrap();
    assert!(d.is_empty(), "{d:?}");
    assert_eq!(snap2.files, snap.files);

    // Modification de contenu à taille égale, ajout, suppression.
    write(w, "region/r.0.0.mca", b"REGION-DATA");
    write(w, "region/r.0.1.mca", b"new");
    fs::remove_file(w.join("playerdata/abc.dat")).unwrap();
    let (d, snap3) = changed_since(&snap, w).unwrap();
    assert_eq!(d.added, vec!["region/r.0.1.mca".to_string()]);
    assert_eq!(d.modified, vec!["region/r.0.0.mca".to_string()]);
    assert_eq!(d.removed, vec!["playerdata/abc.dat".to_string()]);
    assert_eq!(d.changed_files().count(), 2);
    assert!(!d.is_empty());
    assert_eq!(snap3.files.len(), 3);
}

#[test]
fn touched_but_identical_is_not_modified() {
    let t = tempfile::tempdir().unwrap();
    let w = t.path();
    sample_world(w);
    let f = w.join("region/r.0.0.mca");
    age(&f, 3600);
    let snap = Snapshot::capture(w).unwrap();
    age(&f, 1800); // même contenu, autre date
    let (d, next) = changed_since(&snap, w).unwrap();
    assert!(d.is_empty(), "{d:?}");
    assert_ne!(next.files["region/r.0.0.mca"].mtime_ms, snap.files["region/r.0.0.mca"].mtime_ms);
}

#[test]
fn racy_file_is_rehashed_even_if_stamp_matches() {
    let t = tempfile::tempdir().unwrap();
    let w = t.path();
    write(w, "level.dat", b"aaaa");
    let f = w.join("level.dat");
    // Date récente : à la prise, le fichier est dans la fenêtre « récent ».
    let snap = Snapshot::capture(w).unwrap();
    let stamp = fs::metadata(&f).unwrap().modified().unwrap();
    // Même taille, même date, contenu différent.
    fs::write(&f, b"bbbb").unwrap();
    fs::OpenOptions::new().write(true).open(&f).unwrap().set_modified(stamp).unwrap();
    let (d, _) = changed_since(&snap, w).unwrap();
    assert_eq!(d.modified, vec!["level.dat".to_string()]);
}

#[test]
fn first_capture_reports_no_added() {
    let t = tempfile::tempdir().unwrap();
    sample_world(t.path());
    let (d, snap) = diff_against(None, t.path()).unwrap();
    assert!(d.is_empty());
    assert_eq!(snap.files.len(), 3);
}
