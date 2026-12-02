//! Validation des noms, identifiants, chemins Java et arguments JVM.

use super::args::{split_args_shell, BACKSLASH_ESCAPES};
use super::*;

pub(super) fn check_ram(mb: u32) -> Result<()> {
    if mb == RAM_DEFAULT || (MIN_RAM_MB..=MAX_RAM_MB).contains(&mb) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("RAM hors bornes ({MIN_RAM_MB}-{MAX_RAM_MB} Mo) : {mb}")))
    }
}

pub(super) const MAX_JVM_ARGS_CHARS: usize = 2048;
pub(super) const MAX_JAVA_PATH_CHARS: usize = 512;

pub(super) fn validate_java_path(p: &str) -> Result<String> {
    let p = p.trim();
    if p.chars().count() > MAX_JAVA_PATH_CHARS || p.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("chemin Java invalide".into()));
    }
    Ok(p.to_string())
}

pub(super) fn validate_jvm_args(a: &str) -> Result<String> {
    let a = a.trim();
    if a.chars().count() > MAX_JVM_ARGS_CHARS {
        return Err(Error::Invalid(format!("arguments JVM trop longs (max {MAX_JVM_ARGS_CHARS} caractères)")));
    }
    if a.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("arguments JVM : caractères de contrôle interdits".into()));
    }
    if split_args_shell(a, BACKSLASH_ESCAPES).is_err() {
        return Err(Error::Invalid("arguments JVM : guillemet non fermé".into()));
    }
    Ok(a.to_string())
}

pub(super) fn validate_wrapper(w: &str) -> Result<String> {
    let w = w.trim();
    if w.chars().count() > MAX_JVM_ARGS_CHARS {
        return Err(Error::Invalid(format!("commande d'enrobage trop longue (max {MAX_JVM_ARGS_CHARS} caractères)")));
    }
    if w.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("commande d'enrobage : caractères de contrôle interdits".into()));
    }
    if split_args_shell(w, BACKSLASH_ESCAPES).is_err() {
        return Err(Error::Invalid("commande d'enrobage : guillemet non fermé".into()));
    }
    Ok(w.to_string())
}

pub(super) fn is_reserved(stem: &str) -> bool {
    let s = stem.trim_end().to_ascii_uppercase();
    matches!(s.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"]
            .iter()
            .any(|p| s.strip_prefix(p).is_some_and(|d| d.len() == 1 && matches!(d.as_bytes()[0], b'1'..=b'9')))
}

/// Valide et normalise (trim) un nom d'instance.
pub(super) fn validate_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Invalid("nom vide".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Invalid(format!("nom trop long (max {MAX_NAME_CHARS} caractères)")));
    }
    if let Some(c) = name.chars().find(|c| c.is_control() || "<>:\"/\\|?*".contains(*c)) {
        return Err(Error::Invalid(format!("caractère interdit dans le nom : {c:?}")));
    }
    if name.ends_with('.') {
        return Err(Error::Invalid("le nom ne peut pas finir par un point".into()));
    }
    let stem = name.split('.').next().unwrap_or(name);
    if is_reserved(stem) {
        return Err(Error::Invalid(format!("nom réservé : {stem}")));
    }
    Ok(name.to_string())
}

/// Slug ASCII minuscule ; "instance" si rien n'est exploitable.
pub(super) fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = true;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() || is_reserved(&out) {
        "instance".to_string()
    } else {
        out
    }
}

/// Refuse tout id pouvant sortir de la racine : `..`, séparateurs, chemin absolu, caractères exotiques.
pub(super) fn validate_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("id d'instance invalide : {id:?}")))
    }
}
