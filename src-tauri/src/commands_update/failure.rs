//! Classement et message d'un échec de vérification ou de téléchargement.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FailureKind {
    Signature,
    /// Le serveur répond, mais sans version utilisable (plateforme absente de `latest.json`, 404, JSON invalide).
    NoRelease,
    Network,
    Unknown,
}

/// Pure : famille d'une erreur de tauri-plugin-updater / reqwest, d'après son texte (fragile : repli neutre).
pub(super) fn classify(raw: &str) -> FailureKind {
    let raw = raw.to_lowercase();
    let has = |pats: &[&str]| pats.iter().any(|p| raw.contains(p));
    if raw.contains("signature") {
        FailureKind::Signature
    } else if has(&[
        "release json",
        "was not found in the response",
        "fallback platforms",
        "unsupported os",
        "unsupported application architecture",
        "404",
        "expected value at line",
        "invalid type",
        "missing field",
        "eof while parsing",
    ]) {
        FailureKind::NoRelease
    } else if has(&["error sending request", "dns", "connect", "timed out", "timeout", "network is unreachable"]) {
        FailureKind::Network
    } else {
        FailureKind::Unknown
    }
}

pub(super) fn friendly(e: &dyn std::fmt::Display) -> String {
    match classify(&e.to_string()) {
        FailureKind::Signature => "La signature de la mise à jour est invalide : elle n'a pas été installée.".into(),
        FailureKind::NoRelease => "Le serveur de mises à jour n'a pas de version pour ton système. Réessaie plus tard, ou télécharge la dernière version depuis GitHub.".into(),
        FailureKind::Network => "Impossible de joindre le serveur de mises à jour. Vérifie ta connexion Internet.".into(),
        FailureKind::Unknown => "La vérification de la mise à jour a échoué. Réessaie dans un instant.".into(),
    }
}
