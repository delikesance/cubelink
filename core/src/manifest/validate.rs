//! Validation d'un manifeste reçu.

use super::*;
use crate::types::{Error, Manifest, Result};
use std::collections::HashSet;

pub(super) fn check_segment(seg: &str) -> std::result::Result<(), String> {
    if seg.is_empty() {
        return Err("segment vide".into());
    }
    if seg == "." || seg == ".." {
        return Err("segment '.' ou '..'".into());
    }
    if seg.chars().any(|c| c.is_control() || "<>:\"|?*\\".contains(c)) {
        return Err("caractère interdit".into());
    }
    if seg.ends_with('.') || seg.ends_with(' ') {
        return Err("segment finissant par '.' ou espace".into());
    }
    let stem = seg.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if reserved {
        return Err("nom réservé Windows".into());
    }
    Ok(())
}

pub(super) fn check_path(path: &str) -> std::result::Result<(), String> {
    if path.is_empty() {
        return Err("chemin vide".into());
    }
    if path.contains('\\') {
        return Err("contient '\\'".into());
    }
    if path.starts_with('/') {
        return Err("chemin absolu".into());
    }
    let b = path.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Err("lettre de lecteur".into());
    }
    let segs: Vec<&str> = path.split('/').collect();
    if segs.len() < 2 {
        return Err("aucun préfixe de dossier".into());
    }
    if !ALLOWED_PREFIXES.contains(&segs[0]) {
        return Err(format!("préfixe non autorisé : {}", segs[0]));
    }
    for s in segs {
        check_segment(s)?;
    }
    Ok(())
}

/// Valide un manifeste reçu : chemins sûrs, hash bien formés, tailles et nombre bornés.
pub fn validate_manifest(m: &Manifest) -> Result<()> {
    let bad = |msg: String| Err(Error::Invalid(format!("manifeste : {msg}")));
    if m.files.len() > MAX_FILES {
        return bad(format!("trop de fichiers ({} > {MAX_FILES})", m.files.len()));
    }
    if !(1..=100).contains(&m.java_major) {
        return bad(format!("version Java implausible : {}", m.java_major));
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for f in &m.files {
        if let Err(why) = check_path(&f.path) {
            return bad(format!("chemin {:?} refusé : {why}", f.path));
        }
        if crate::mrpack::has_dangerous_ext(&f.path) {
            return bad(format!("fichier exécutable refusé : {:?}", f.path));
        }
        if !seen.insert(f.path.to_ascii_lowercase()) {
            return bad(format!("doublon : {:?}", f.path));
        }
        if f.sha256.len() != 64 || !f.sha256.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return bad(format!("sha256 mal formé pour {:?}", f.path));
        }
        if f.size > MAX_FILE_SIZE {
            return bad(format!("taille implausible pour {:?} : {}", f.path, f.size));
        }
        let is_jar = f.path.starts_with("mods/") && f.path.to_ascii_lowercase().ends_with(".jar");
        if f.cf_fingerprint.is_some() && !is_jar {
            return bad(format!("empreinte CurseForge non autorisée hors des jars de mods/ : {:?}", f.path));
        }
        if let Some(h) = &f.sha1 {
            if !is_jar {
                return bad(format!("sha1 non autorisé hors des jars de mods/ : {:?}", f.path));
            }
            if h.len() != 40 || !h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
                return bad(format!("sha1 mal formé pour {:?}", f.path));
            }
        }
        total = total.saturating_add(f.size);
    }
    if total > MAX_TOTAL_SIZE {
        return bad(format!("taille totale implausible : {total}"));
    }
    Ok(())
}
