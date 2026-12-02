//! Alias (identifiant source vers objet du magasin) et cache de téléchargement.

use super::*;
use crate::providers::modrinth_api::VersionFile;
use crate::store::index::StoreIndex;
use crate::types::{Error, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub(super) static ALIAS_LOCK: Mutex<()> = Mutex::new(());
pub(super) static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) fn alias_path(store_root: &Path) -> PathBuf {
    store_root.join("aliases.json")
}

pub(super) fn read_aliases(store_root: &Path) -> BTreeMap<String, String> {
    std::fs::read(alias_path(store_root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub(super) fn add_aliases(store_root: &Path, keys: &[String], sha256: &str) -> Result<()> {
    let _g = ALIAS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut map = read_aliases(store_root);
    for k in keys {
        map.insert(k.clone(), sha256.to_string());
    }
    let tmp =
        store_root.join(format!(".aliases.{}-{}.tmp", std::process::id(), TMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
    let json = serde_json::to_vec_pretty(&map).map_err(|e| Error::Other(e.to_string()))?;
    std::fs::write(&tmp, json)?;
    if let Err(e) = std::fs::rename(&tmp, alias_path(store_root)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Clés d'alias, par ordre de préférence (sha512 puis sha1).
pub(super) fn alias_keys(file: &VersionFile) -> Vec<String> {
    let mut v = Vec::new();
    if !file.hashes.sha512.is_empty() {
        v.push(format!("sha512:{}", file.hashes.sha512.to_ascii_lowercase()));
    }
    if !file.hashes.sha1.is_empty() {
        v.push(format!("sha1:{}", file.hashes.sha1.to_ascii_lowercase()));
    }
    v
}

pub(super) fn cached(file: &VersionFile, store_root: &Path, index: &StoreIndex) -> Result<Option<StoredObject>> {
    let aliases = read_aliases(store_root);
    for key in alias_keys(file) {
        let Some(sha) = aliases.get(&key) else { continue };
        let Some(entry) = index.get(sha)? else { continue };
        let path = store_root.join(&entry.rel_path);
        let ok = std::fs::metadata(&path).map(|m| m.is_file() && m.len() == entry.size).unwrap_or(false)
            && (file.size == 0 || file.size == entry.size);
        if ok {
            // Réutilisé : rafraîchit l'âge pour qu'un balayage concurrent ne le retire pas avant sa liaison.
            index.touch(&entry.sha256)?;
            return Ok(Some(StoredObject {
                sha256: entry.sha256,
                rel_path: entry.rel_path,
                size: entry.size,
                from_cache: true,
            }));
        }
    }
    Ok(None)
}

// ---------- Téléchargement ----------
