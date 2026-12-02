//! Lecture et analyse de `modrinth.index.json`.

use super::*;
use crate::types::{Loader, LoaderSpec, Result};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

pub(super) fn loader_from(deps: &BTreeMap<String, String>) -> Result<LoaderSpec> {
    let mut found = Vec::new();
    for (key, loader) in [
        ("fabric-loader", Loader::Fabric),
        ("quilt-loader", Loader::Quilt),
        ("neoforge", Loader::NeoForge),
        ("forge", Loader::Forge),
    ] {
        if let Some(v) = deps.get(key) {
            found.push(LoaderSpec { loader, version: v.trim().to_string() });
        }
    }
    match found.len() {
        0 => Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        1 => {
            let l = found.remove(0);
            if l.version.is_empty() {
                return Err(invalid("version du loader vide"));
            }
            Ok(l)
        }
        _ => Err(invalid("plusieurs loaders déclarés dans dependencies")),
    }
}

pub(super) fn parse_index_bytes(bytes: &[u8]) -> Result<MrpackIndex> {
    let raw: RawIndex = serde_json::from_slice(bytes).map_err(|e| invalid(format!("{INDEX_NAME} invalide : {e}")))?;
    if raw.format_version != 1 {
        return Err(invalid(format!("formatVersion non supporté : {}", raw.format_version)));
    }
    if raw.game.as_deref().is_some_and(|g| g != "minecraft") {
        return Err(invalid("jeu non supporté (minecraft attendu)"));
    }
    let minecraft = raw.dependencies.get("minecraft").map(|s| s.trim().to_string()).unwrap_or_default();
    if minecraft.is_empty() {
        return Err(invalid("dépendance minecraft absente"));
    }
    let loader = loader_from(&raw.dependencies)?;
    let mut files = Vec::with_capacity(raw.files.len());
    let mut seen = HashSet::new();
    for f in raw.files {
        validate_file_path(&f.path)?;
        if !seen.insert(f.path.to_ascii_lowercase()) {
            return Err(invalid(format!("chemin dupliqué dans le pack : {:?}", f.path)));
        }
        if f.downloads.is_empty() {
            return Err(invalid(format!("{} : aucune URL de téléchargement", f.path)));
        }
        if f.hashes.sha1.is_empty() && f.hashes.sha512.is_empty() {
            return Err(invalid(format!("{} : aucun hash", f.path)));
        }
        let provenance = modrinth_project_from_url(&f.downloads);
        files.push(MrpackFile {
            path: f.path,
            sha1: f.hashes.sha1,
            sha512: f.hashes.sha512,
            downloads: f.downloads,
            file_size: f.file_size,
            env: f.env,
            unverified: false,
            tolerant: false,
            provenance,
        });
    }
    Ok(MrpackIndex { name: raw.name, version_id: raw.version_id, minecraft, loader, files })
}

/// Lit et valide `modrinth.index.json`.
pub fn parse_index(zip_path: &Path) -> Result<MrpackIndex> {
    let mut archive = open_zip(zip_path)?;
    let bytes = read_index_json(&mut archive)?;
    parse_index_bytes(&bytes)
}

// ---------- Overrides ----------
