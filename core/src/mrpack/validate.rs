//! Validation des chemins, extensions, URLs et ouverture sûre du zip.

use super::*;
use crate::types::{Error, Result};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

pub(super) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

// ---------- Validation des chemins ----------

/// Nom de fichier à extension exécutable (`DANGEROUS_EXT`), quel que soit le dossier.
pub fn has_dangerous_ext(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name);
    match last.rsplit_once('.') {
        Some((_, ext)) => DANGEROUS_EXT.iter().any(|d| ext.eq_ignore_ascii_case(d)),
        None => false,
    }
}

/// Valide un chemin relatif du pack (séparateur `/` uniquement). Retourne le premier segment.
pub(crate) fn validate_rel(path: &str) -> Result<&str> {
    let bad = |why: &str| invalid(format!("chemin du pack refusé ({why}) : {path:?}"));
    if path.is_empty() {
        return Err(bad("vide"));
    }
    if path.starts_with('/') {
        return Err(bad("absolu"));
    }
    if path.contains('\\') {
        return Err(bad("antislash"));
    }
    if path.contains(':') {
        return Err(bad("lettre de lecteur ou flux"));
    }
    if path.chars().any(|c| c.is_control()) {
        return Err(bad("caractère de contrôle"));
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(bad("segment vide, '.' ou '..'"));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(bad("segment finissant par '.' ou espace"));
        }
    }
    if has_dangerous_ext(path) {
        return Err(bad("extension exécutable"));
    }
    Ok(path.split('/').next().unwrap_or(path))
}

pub(crate) fn validate_file_path(path: &str) -> Result<()> {
    let first = validate_rel(path)?;
    if !path.contains('/') || !FILE_DIRS.contains(&first) {
        return Err(invalid(format!(
            "chemin du pack hors des dossiers autorisés ({}) : {path:?}",
            FILE_DIRS.join(", ")
        )));
    }
    Ok(())
}

pub(crate) fn check_url(url: &str, opts: &ImportOptions) -> Result<()> {
    let u = url::Url::parse(url).map_err(|e| invalid(format!("URL invalide {url:?} : {e}")))?;
    match u.scheme() {
        "https" => {}
        "http" if opts.allow_http => {}
        s => return Err(invalid(format!("schéma refusé ({s}) : {url}"))),
    }
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if !opts.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        return Err(invalid(format!("hôte de téléchargement non autorisé ({host}) : {url}")));
    }
    Ok(())
}

// ---------- Index ----------

pub(super) fn read_index_json(archive: &mut ZipArchive<File>) -> Result<Vec<u8>> {
    let entry = archive.by_name(INDEX_NAME).map_err(|_| invalid(format!("{INDEX_NAME} absent du pack")))?;
    if entry.size() > MAX_INDEX_BYTES {
        return Err(invalid(format!("{INDEX_NAME} trop gros")));
    }
    let mut buf = Vec::new();
    entry
        .take(MAX_INDEX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| invalid(format!("{INDEX_NAME} illisible : {e}")))?;
    if buf.len() as u64 > MAX_INDEX_BYTES {
        return Err(invalid(format!("{INDEX_NAME} trop gros")));
    }
    Ok(buf)
}

pub(crate) fn open_zip(zip_path: &Path) -> Result<ZipArchive<File>> {
    let f = File::open(zip_path)?;
    let a = ZipArchive::new(f).map_err(|e| invalid(format!("archive de modpack invalide : {e}")))?;
    if a.len() > MAX_ENTRIES {
        return Err(invalid("trop d'entrées dans l'archive"));
    }
    Ok(a)
}
