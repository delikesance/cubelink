//! Adaptateur de la Modrinth App (lecture d'une copie de `app.db`).

use super::*;
use crate::mods::validate_file_name;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) struct TempDb(PathBuf);
impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Lit les profils de `app.db` sur une COPIE (avec son journal WAL : l'app peut tourner), jamais sur l'original.
/// `None` si la base est absente, illisible ou d'un schéma inattendu.
pub(super) fn read_modrinth_profiles(db: &Path) -> Option<Vec<[Option<String>; 5]>> {
    let meta = fs::symlink_metadata(db).ok()?;
    if !meta.is_file() || meta.len() > MAX_DB_BYTES {
        return None;
    }
    let tmp = TempDb(std::env::temp_dir().join(format!("cubelink-mrdb-{}", uuid::Uuid::new_v4())));
    fs::create_dir_all(&tmp.0).ok()?;
    let copy = tmp.0.join("app.db");
    fs::copy(db, &copy).ok()?;
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    if fs::symlink_metadata(&wal).map(|m| m.is_file() && m.len() <= MAX_DB_BYTES).unwrap_or(false) {
        let _ = fs::copy(&wal, tmp.0.join("app.db-wal"));
    }
    let conn = rusqlite::Connection::open(&copy).ok()?;
    let cols: BTreeSet<String> = {
        let mut st = conn.prepare("PRAGMA table_info(profiles)").ok()?;
        let rows = st.query_map([], |r| r.get::<_, String>(1)).ok()?;
        rows.flatten().collect()
    };
    if !["path", "name", "game_version", "mod_loader"].iter().all(|c| cols.contains(*c)) {
        return None;
    }
    let version_col = if cols.contains("mod_loader_version") { "mod_loader_version" } else { "NULL" };
    let sql = format!("SELECT path, name, game_version, mod_loader, {version_col} FROM profiles");
    let mut st = conn.prepare(&sql).ok()?;
    let rows = st
        .query_map([], |r| {
            let mut out: [Option<String>; 5] = Default::default();
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = r.get::<_, Option<String>>(i).ok().flatten();
            }
            Ok(out)
        })
        .ok()?;
    Some(rows.flatten().collect())
}

/// Profils de la Modrinth App : `root` contient `app.db` et `profiles/`.
pub(super) fn scan_modrinth(root: &Path) -> Vec<DetectedInstance> {
    let Some(rows) = read_modrinth_profiles(&root.join("app.db")) else { return Vec::new() };
    let mut out = Vec::new();
    for [path, name, mc, loader, version] in rows {
        let (Some(path), Some(mc)) = (path, mc) else { continue };
        let mc = mc.trim().to_string();
        // Le nom du dossier vient d'une base non fiable : un simple nom, sans séparateur ni `..`.
        if mc.is_empty() || validate_file_name(&path).is_err() {
            continue;
        }
        let dir = root.join("profiles").join(&path);
        if !real_dir(&dir) {
            continue;
        }
        let loader = loader_from_name(loader.as_deref().unwrap_or(""), version.as_deref().unwrap_or(""), &mc);
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| path.clone());
        out.push(finish(Launcher::Modrinth, name, &dir, &dir, mc, loader));
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

// ---------- Détection ----------
