//! Erreur commune et alias de résultat.

/// Erreur commune. Les variantes sont volontairement larges ; chaque module ajoute du contexte via `Other`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("réseau : {0}")]
    Network(String),
    #[error("intégrité : hash attendu {expected}, obtenu {actual}")]
    Integrity { expected: String, actual: String },
    #[error("authentification : {0}")]
    Auth(String),
    #[error("introuvable : {0}")]
    NotFound(String),
    #[error("entrée invalide : {0}")]
    Invalid(String),
    #[error("annulé")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Hash SHA-256 en hexadécimal minuscule (64 caractères). C'est le hash du manifeste.
pub type Sha256Hex = String;
