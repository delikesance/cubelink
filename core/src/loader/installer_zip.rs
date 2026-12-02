//! Lecture sûre du jar installeur (Forge, NeoForge) : zip borné, noms d'entrées contrôlés.

use std::io::Read;
use std::path::Path;

use crate::types::{Error, Result};

const MAX_ENTRIES: usize = 100_000;

pub(super) fn check_rel(rel: &str) -> Result<()> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.split('/').any(|s| s == "..") {
        return Err(Error::Invalid(format!("chemin invalide « {rel} »")));
    }
    Ok(())
}

pub(super) fn open_checked(path: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    let file = std::fs::File::open(path)?;
    let mut ar = zip::ZipArchive::new(file).map_err(|e| Error::Invalid(format!("installeur illisible : {e}")))?;
    if ar.len() > MAX_ENTRIES {
        return Err(Error::Invalid("installeur : trop d'entrées".into()));
    }
    for i in 0..ar.len() {
        let entry = ar.by_index(i).map_err(|e| Error::Invalid(format!("installeur corrompu : {e}")))?;
        if entry.enclosed_name().is_none() {
            return Err(Error::Invalid(format!(
                "installeur : entrée dangereuse « {} »",
                String::from_utf8_lossy(entry.name_raw())
            )));
        }
    }
    Ok(ar)
}

pub(super) fn read_entry(ar: &mut zip::ZipArchive<std::fs::File>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let name = name.trim_start_matches('/');
    check_rel(name)?;
    let entry = ar.by_name(name).map_err(|_| Error::NotFound(format!("{name} dans l'installeur")))?;
    if entry.size() > limit {
        return Err(Error::Invalid(format!("installeur : « {name} » trop volumineux")));
    }
    let mut buf = Vec::new();
    entry.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(Error::Invalid(format!("installeur : « {name} » trop volumineux")));
    }
    Ok(buf)
}
