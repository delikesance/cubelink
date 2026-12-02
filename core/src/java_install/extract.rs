//! Extraction des archives zip et tar.gz du JRE.

use super::*;
use crate::types::{Error, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Extrait le zip dans `dest` et renvoie le dossier « home » (racine ou unique sous-dossier contenant `bin/java`).
pub(super) fn extract_zip(archive: &Path, dest: &Path, cancel: &AtomicBool) -> Result<PathBuf> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| Error::Invalid(format!("zip invalide : {e}")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::Invalid(format!("trop d'entrées dans l'archive : {}", zip.len())));
    }
    std::fs::create_dir_all(dest)?;
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    for i in 0..zip.len() {
        check(cancel)?;
        let mut entry = zip.by_index(i).map_err(|e| Error::Invalid(format!("zip invalide : {e}")))?;
        let rel = entry.enclosed_name().ok_or_else(|| {
            Error::Invalid(format!("chemin dangereux dans l'archive : {}", String::from_utf8_lossy(entry.name_raw())))
        })?;
        if rel.is_absolute() || rel.has_root() {
            return Err(Error::Invalid(format!(
                "chemin absolu dans l'archive : {}",
                String::from_utf8_lossy(entry.name_raw())
            )));
        }
        if let Some(mode) = entry.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(Error::Invalid(format!(
                    "lien symbolique refusé : {}",
                    String::from_utf8_lossy(entry.name_raw())
                )));
            }
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut f = std::fs::File::create(&out)?;
        let mut written: u64 = 0;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            total += n as u64;
            if written > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
                return Err(Error::Invalid("taille décompressée excessive".into()));
            }
            f.write_all(&buf[..n])?;
        }
    }
    find_home(dest)
}

/// Extrait un `.tar.gz` (JRE Linux) : droits d'exécution conservés, chemins confinés à `dest`,
/// liens ignorés (Adoptium n'en met que dans `legal/`), mêmes plafonds de taille que le zip.
pub(super) fn extract_tar_gz(archive: &Path, dest: &Path, cancel: &AtomicBool) -> Result<PathBuf> {
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    tar.set_preserve_permissions(true);
    tar.set_overwrite(true);
    std::fs::create_dir_all(dest)?;
    let bad = |e: std::io::Error| Error::Invalid(format!("tar.gz invalide : {e}"));
    let mut total: u64 = 0;
    for (n, entry) in tar.entries().map_err(bad)?.enumerate() {
        check(cancel)?;
        if n >= MAX_ENTRIES {
            return Err(Error::Invalid("trop d'entrées dans l'archive".into()));
        }
        let mut entry = entry.map_err(bad)?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let rel = entry.path().map_err(bad)?.into_owned();
        if rel.is_absolute() || rel.has_root() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(Error::Invalid(format!("chemin dangereux dans l'archive : {}", rel.display())));
        }
        let size = entry.header().size().map_err(bad)?;
        total += size;
        if size > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
            return Err(Error::Invalid("taille décompressée excessive".into()));
        }
        // `unpack_in` refuse aussi tout chemin qui sortirait de `dest`.
        if !entry.unpack_in(dest).map_err(bad)? {
            return Err(Error::Invalid(format!("chemin dangereux dans l'archive : {}", rel.display())));
        }
    }
    find_home(dest)
}

/// Dossier « home » du JRE : `dest` ou son unique sous-dossier contenant `bin/java`.
pub(super) fn find_home(dest: &Path) -> Result<PathBuf> {
    if dest.join(java_exe_rel()).is_file() {
        return Ok(dest.to_path_buf());
    }
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(dest)?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.retain(|d| d.join(java_exe_rel()).is_file());
    match dirs.len() {
        1 => Ok(dirs.remove(0)),
        _ => Err(Error::Invalid(format!("{} introuvable dans l'archive", java_exe_rel()))),
    }
}
