//! Plan des fichiers à importer et copie dans le magasin.

use super::*;
use crate::mrpack::has_dangerous_ext;
use crate::store::index::{object_rel_path, StoreIndex};
use crate::types::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Planned {
    pub(super) rel: String,
    pub(super) src: PathBuf,
    pub(super) size: u64,
    /// Fichier immuable : ingéré dans le magasin puis lié. Sinon copie.
    pub(super) store: bool,
}

/// Segment de chemin acceptable : ce que `safe_join` accepterait, sans caractère de contrôle.
pub(super) fn clean_segment(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains([':', '\\', '/', '\0'])
        && !name.chars().any(|c| c.is_control())
}

/// Fichiers jamais rejoués : verrou de monde en cours d'usage dans l'autre lanceur.
pub(super) fn ignored_name(name: &str) -> bool {
    name == "session.lock" || name.contains(".cubelink-tmp-")
}

pub(super) fn immutable_kind(dir: &str, name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    match dir {
        "mods" => l.ends_with(".jar") || l.ends_with(".jar.disabled"),
        "resourcepacks" | "shaderpacks" => l.ends_with(".zip"),
        _ => false,
    }
}

/// Liste ce qui sera importé. Ne suit aucun lien symbolique ; ignore (sans échouer) les noms douteux.
pub(super) fn plan_files(game: &Path, max_bytes: u64, cancel: &AtomicBool) -> Result<Vec<Planned>> {
    let mut out: Vec<Planned> = Vec::new();
    let mut total = 0u64;
    let mut add = |out: &mut Vec<Planned>, rel: String, src: PathBuf, size: u64, store: bool| -> Result<()> {
        total = total.saturating_add(size);
        if total > max_bytes {
            return Err(Error::Invalid(format!(
                "l'instance pèse plus de {} Go : import refusé",
                max_bytes / (1024 * 1024 * 1024)
            )));
        }
        if out.len() >= MAX_FILES {
            return Err(Error::Invalid("l'instance contient trop de fichiers".into()));
        }
        out.push(Planned { rel, src, size, store });
        Ok(())
    };
    for file in IMPORT_FILES {
        let p = game.join(file);
        if let Ok(m) = fs::symlink_metadata(&p) {
            if m.is_file() {
                add(&mut out, (*file).to_string(), p, m.len(), false)?;
            }
        }
    }
    for dir in IMPORT_DIRS {
        let root = game.join(dir);
        if !real_dir(&root) {
            continue;
        }
        let mut stack = vec![(root, String::from(*dir))];
        while let Some((cur, rel)) = stack.pop() {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            let Ok(rd) = fs::read_dir(&cur) else { continue };
            for e in rd.flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
                if !clean_segment(&name) || ignored_name(&name) {
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                let child_rel = format!("{rel}/{name}");
                if ft.is_dir() {
                    stack.push((e.path(), child_rel));
                } else if ft.is_file() && !has_dangerous_ext(&name) {
                    let Ok(m) = e.metadata() else { continue };
                    add(&mut out, child_rel, e.path(), m.len(), immutable_kind(dir, &name))?;
                }
                // Lien symbolique ou fichier spécial : ignoré.
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// Copie `src` dans le magasin (hash calculé pendant la copie : un fichier modifié entre-temps reste cohérent),
/// puis inscrit l'objet dans l'index. Renvoie `(sha256, taille)`.
pub(super) fn ingest(src: &Path, store_root: &Path, index: &StoreIndex, cancel: &AtomicBool) -> Result<(String, u64)> {
    let tmp_dir = store_root.join(".tmp");
    fs::create_dir_all(&tmp_dir)?;
    let tmp = tmp_dir.join(format!("{}.part", uuid::Uuid::new_v4()));
    let copied = (|| -> Result<(String, u64)> {
        let mut r = File::open(src)?;
        let mut w = File::create(&tmp)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            w.write_all(&buf[..n])?;
            size += n as u64;
        }
        w.flush()?;
        Ok((hex::encode(h.finalize()), size))
    })();
    let (sha, size) = match copied {
        Ok(x) => x,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let rel = object_rel_path(&sha)?;
    let dest = store_root.join(&rel);
    let placed = (|| -> Result<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if !dest.exists() {
            if let Err(e) = fs::rename(&tmp, &dest) {
                if !dest.exists() {
                    return Err(e.into());
                }
            }
        }
        index.insert(&sha, &rel, size)
    })();
    let _ = fs::remove_file(&tmp);
    placed?;
    Ok((sha, size))
}
