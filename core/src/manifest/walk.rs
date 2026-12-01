//! Parcours borné de l'instance.

use super::*;
use crate::types::Result;
use std::fs;
use std::path::Path;

pub(super) fn walk(
    root: &Path,
    dir: &Path,
    rel: &str,
    jars_only: bool,
    out: &mut Vec<(String, std::path::PathBuf)>,
    report: &mut ManifestReport,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let os_name = e.file_name();
        let Some(name) = os_name.to_str() else {
            report.skipped.push((format!("{rel}/{}", os_name.to_string_lossy()), "nom non UTF-8".into()));
            continue;
        };
        let rel_path = format!("{rel}/{name}");
        let path = e.path();
        let meta = fs::symlink_metadata(&path)?;
        if is_hidden(name, &meta) {
            report.skipped.push((rel_path, "fichier caché ou système".into()));
            continue;
        }
        if let Err(why) = check_segment(name) {
            report.skipped.push((rel_path, why));
            continue;
        }
        let mut is_dir = meta.is_dir();
        if meta.file_type().is_symlink() {
            match path.canonicalize() {
                Ok(t) if t.starts_with(root) => {
                    let tm = fs::metadata(&t)?;
                    if tm.is_dir() {
                        report.skipped.push((rel_path, "lien symbolique vers un dossier".into()));
                        continue;
                    }
                    is_dir = false;
                }
                Ok(_) => {
                    report.skipped.push((rel_path, "lien symbolique hors du dossier".into()));
                    continue;
                }
                Err(_) => {
                    report.skipped.push((rel_path, "lien symbolique cassé".into()));
                    continue;
                }
            }
        } else if !is_dir && !meta.is_file() {
            report.skipped.push((rel_path, "ni fichier ni dossier".into()));
            continue;
        }
        if is_dir {
            walk(root, &path, &rel_path, jars_only, out, report)?;
            continue;
        }
        if jars_only && !name.to_ascii_lowercase().ends_with(".jar") {
            report.skipped.push((rel_path, "pas un .jar".into()));
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if crate::mrpack::has_dangerous_ext(name) {
            report.skipped.push((rel_path, "fichier exécutable".into()));
            continue;
        }
        if lower.ends_with(".lock") {
            report.skipped.push((rel_path, "fichier de verrou (propre au jeu qui tourne)".into()));
            continue;
        }
        if SECRET_HINTS.iter().any(|h| lower.contains(h)) {
            report.skipped.push((rel_path, "nom évoquant un jeton ou un identifiant".into()));
            continue;
        }
        out.push((rel_path, path));
    }
    Ok(())
}

// ---------- Hash canonique ----------
