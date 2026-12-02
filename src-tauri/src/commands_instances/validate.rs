//! Validation locale des demandes d'instances (identifiants, création, chemin de modpack).

use std::path::{Path, PathBuf};

use core_lib::instance::{MAX_RAM_MB, MIN_RAM_MB};
use core_lib::types::{Loader, LoaderSpec};

use crate::install::safe_version;

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Validation locale (sans réseau) d'une demande de création.
pub fn validate_create(name: &str, minecraft: &str, loader: &LoaderSpec, ram_mb: u32) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("le nom de l'instance est vide".into());
    }
    if n.chars().count() > 64 {
        return Err("le nom de l'instance est trop long (64 caractères maximum)".into());
    }
    if !safe_version(minecraft) {
        return Err("version de Minecraft invalide".into());
    }
    if loader.loader != Loader::Vanilla && !loader.version.is_empty() && !safe_version(&loader.version) {
        return Err("version du loader invalide".into());
    }
    if loader.loader == Loader::Vanilla && !loader.version.is_empty() {
        return Err("une instance vanilla n'a pas de version de loader".into());
    }
    if ram_mb != core_lib::instance::RAM_DEFAULT && !(MIN_RAM_MB..=MAX_RAM_MB).contains(&ram_mb) {
        return Err(format!("la mémoire doit être comprise entre {MIN_RAM_MB} et {MAX_RAM_MB} Mo"));
    }
    Ok(())
}

/// Le fichier doit exister et porter l'extension `.mrpack` ou `.zip`.
pub fn validate_mrpack_path(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    let ext_ok = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mrpack") || e.eq_ignore_ascii_case("zip"));
    if !ext_ok {
        return Err("le fichier doit avoir l'extension .mrpack ou .zip".into());
    }
    if !p.is_file() {
        return Err("le fichier du modpack est introuvable".into());
    }
    p.canonicalize().map_err(|_| "le fichier du modpack est illisible".to_string())
}
