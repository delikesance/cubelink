//! Planification et extraction des `overrides/`.

use super::*;
use crate::types::{Error, Result};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use zip::ZipArchive;

/// Préfixes des dossiers du zip copiés tels quels dans l'instance.
pub(crate) struct Layout {
    pub(crate) common: String,
    pub(crate) client: Option<String>,
}

impl Layout {
    pub(crate) fn mrpack() -> Self {
        Self { common: "overrides/".into(), client: Some("client-overrides/".into()) }
    }
}

pub(crate) struct OverrideEntry {
    pub(crate) index: usize,
    pub(crate) rel: String,
}

/// Valide toutes les entrées d'overrides (zip-slip, extensions, bombe) sans rien écrire.
/// Retourne les entrées dans l'ordre d'application (`overrides/` puis `client-overrides/`).
pub(crate) fn plan_overrides(
    archive: &mut ZipArchive<File>,
    opts: &ImportOptions,
    layout: &Layout,
) -> Result<Vec<OverrideEntry>> {
    let mut common = Vec::new();
    let mut client = Vec::new();
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let e = archive.by_index_raw(i).map_err(|e| invalid(format!("entrée {i} illisible : {e}")))?;
        let name = e.name().map_err(|e| invalid(format!("entrée {i} : nom illisible : {e}")))?.into_owned();
        let (prefix, is_client) = if let Some(r) = layout.client.as_deref().and_then(|c| name.strip_prefix(c)) {
            (r, true)
        } else if let Some(r) = name.strip_prefix(layout.common.as_str()) {
            (r, false)
        } else {
            continue;
        };
        if prefix.is_empty() {
            continue; // dossier racine
        }
        if let Some(mode) = e.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(invalid(format!("lien symbolique refusé dans l'archive : {name:?}")));
            }
        }
        let is_dir = name.ends_with('/');
        let rel = prefix.trim_end_matches('/');
        if is_dir {
            if !rel.is_empty() {
                validate_rel(rel)?;
            }
            continue;
        }
        validate_rel(rel)?;
        let size = e.size();
        let comp = e.compressed_size();
        if size >= 1024 * 1024 && comp > 0 && size / comp > opts.max_ratio {
            return Err(invalid(format!("ratio de compression suspect (zip bomb) : {name:?}")));
        }
        total = total.saturating_add(size);
        if total > opts.max_total_bytes {
            return Err(invalid("taille décompressée totale trop grande (zip bomb)"));
        }
        let entry = OverrideEntry { index: i, rel: rel.to_string() };
        if is_client {
            client.push(entry);
        } else {
            common.push(entry);
        }
    }
    common.extend(client);
    Ok(common)
}

pub(crate) fn extract_overrides(
    archive: &mut ZipArchive<File>,
    plan: &[OverrideEntry],
    game_dir: &Path,
    opts: &ImportOptions,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut budget = opts.max_total_bytes;
    for item in plan {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let entry = archive.by_index(item.index).map_err(|e| invalid(format!("{} : {e}", item.rel)))?;
        let declared = entry.size();
        let mut dest = game_dir.to_path_buf();
        for seg in item.rel.split('/') {
            dest.push(seg);
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Un fichier déjà installé peut être un hardlink vers le magasin : ne jamais écrire à travers.
        if std::fs::symlink_metadata(&dest).is_ok() {
            std::fs::remove_file(&dest)?;
        }
        let mut out = File::create(&dest)?;
        let limit = declared.min(budget);
        let mut reader = entry.take(limit + 1);
        let written = std::io::copy(&mut reader, &mut out)?;
        out.flush()?;
        if written > declared || written > budget {
            drop(out);
            let _ = std::fs::remove_file(&dest);
            return Err(invalid(format!("{} : taille réelle supérieure à celle déclarée (zip bomb)", item.rel)));
        }
        budget -= written;
    }
    Ok(())
}

// ---------- Import ----------

pub(crate) fn sanitize_name(name: &str) -> String {
    let cleaned: String =
        name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    let cleaned: String = cleaned.trim().chars().take(64).collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "Modpack".to_string()
    } else {
        cleaned
    }
}
