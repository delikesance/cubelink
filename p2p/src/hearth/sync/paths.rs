//! Erreurs et règles de nommage des fichiers d'un monde.

use std::collections::HashSet;

use thiserror::Error;

use super::{MAX_PATH_BYTES, MAX_WORLD_DEPTH};

/// Erreurs de synchronisation des mondes (messages affichables).
#[derive(Debug, Error)]
pub enum SyncError {
    #[error("erreur disque ({context}) : {message}")]
    Io { context: String, message: String },
    #[error("magasin de blobs : {0}")]
    Store(String),
    #[error("transfert impossible : {0}")]
    Net(String),
    #[error("monde invalide : {0}")]
    Invalid(String),
    #[error("le monde reçu ne fait pas la taille annoncée ({got} octets au lieu de {expected})")]
    SizeMismatch { expected: u64, got: u64 },
    #[error("monde trop gros ({0} octets)")]
    TooLarge(u64),
    #[error("aucun membre joignable ne peut fournir cette version")]
    NoPeer,
    #[error("cette version fait {} contre {} pour la précédente : elle demande une confirmation", human_size(*.expected), human_size(*.previous))]
    Oversize { expected: u64, previous: u64 },
    #[error("pas assez de place sur le disque : il faut {} de libre et il en reste {}", human_size(*.need), human_size(*.free))]
    NoSpace { need: u64, free: u64 },
}

/// Taille lisible (« 3,5 Go »), pour les messages.
pub fn human_size(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} Go", b / GIB).replace('.', ",")
    } else {
        format!("{:.0} Mo", (b / MIB).max(1.0))
    }
}

pub(super) fn io_err(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> SyncError {
    let context = context.into();
    move |e| SyncError::Io { context, message: e.to_string() }
}

pub(super) fn store_err(e: impl std::fmt::Display) -> SyncError {
    SyncError::Store(e.to_string())
}

// ---------------------------------------------------------------------------------------------------------
// Validation des chemins
// ---------------------------------------------------------------------------------------------------------

pub(super) fn check_segment(seg: &str) -> Result<(), String> {
    if seg.is_empty() {
        return Err("segment vide".into());
    }
    if seg == "." || seg == ".." {
        return Err("segment '.' ou '..'".into());
    }
    if seg.chars().count() > 255 {
        return Err("segment trop long".into());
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

/// Valide un chemin relatif d'un monde (séparateur `/`) : en forme NFC, ni absolu, ni `..`, ni nom réservé Windows,
/// ni caractère interdit, ni exécutable, borné en longueur et en profondeur. Même fonction à la publication
/// ([`scan_world`]) et à la réception ([`check_names`]).
pub fn check_world_path(path: &str) -> Result<(), String> {
    if !unicode_normalization::is_nfc(path) {
        return Err("chemin non normalisé (NFC)".into());
    }
    if path.is_empty() {
        return Err("chemin vide".into());
    }
    if path.len() > MAX_PATH_BYTES {
        return Err("chemin trop long".into());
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
    if segs.len() > MAX_WORLD_DEPTH {
        return Err("trop de dossiers imbriqués".into());
    }
    for s in segs {
        check_segment(s)?;
    }
    if core_lib::mrpack::has_dangerous_ext(path) {
        return Err("fichier exécutable".into());
    }
    Ok(())
}

/// Fichier qui n'entre jamais dans un monde publié : `session.lock` (verrou du jeu) et `*.tmp`.
pub fn is_excluded(name: &str) -> bool {
    core_lib::hearth::world::is_excluded(name)
}

/// Clé de collision d'un chemin sur un disque insensible à la casse : minuscules du chemin NFC.
pub fn collision_key(path: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    path.nfc().collect::<String>().to_lowercase()
}

/// Détecte les collisions d'un ensemble de chemins : doublons (casse comprise) et fichier/dossier de même nom
/// (`a` et `a/b`).
pub(super) fn check_collisions<'a>(names: impl Iterator<Item = &'a str>) -> Result<usize, String> {
    let mut files = HashSet::new();
    let mut dirs = HashSet::new();
    let mut n = 0usize;
    for name in names {
        let key = collision_key(name);
        if !files.insert(key.clone()) {
            return Err(format!("doublon : {name:?}"));
        }
        let mut prefix = String::new();
        let parts: Vec<&str> = key.split('/').collect();
        for seg in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            dirs.insert(prefix.clone());
        }
        n += 1;
    }
    if let Some(clash) = files.iter().find(|f| dirs.contains(*f)) {
        return Err(format!("{clash:?} est à la fois un fichier et un dossier"));
    }
    Ok(n)
}

/// Valide les noms d'une collection : chacun sûr, aucune collision (casse, forme Unicode, fichier/dossier).
pub(super) fn check_names<'a>(names: impl Iterator<Item = &'a str>) -> Result<usize, SyncError> {
    let names: Vec<&str> = names.collect();
    for name in &names {
        check_world_path(name).map_err(|why| SyncError::Invalid(format!("chemin {name:?} refusé : {why}")))?;
    }
    check_collisions(names.into_iter()).map_err(SyncError::Invalid)
}
