//! Tâche P2m : téléchargement d'un fichier Modrinth via le magasin adressé par contenu.
//!
//! Flux : alias (sha512/sha1 Modrinth -> sha256) -> cache ; sinon téléchargement en flux vers un
//! temporaire du magasin, une seule passe de hash (sha1 + sha256 + sha512), vérification contre
//! Modrinth, rename atomique vers `object_rel_path(sha256)`, `insert` dans l'index.
//!
//! Limite : `StoreIndex` n'a pas de table d'alias (et on ne le modifie pas) ; les alias sont donc
//! dans `store_root/aliases.json`, écrit atomiquement. Le crate `sha1` n'est pas une dépendance :
//! une implémentation SHA-1 minimale est incluse ici.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use crate::types::Error;

/// Objet présent dans le magasin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub sha256: String,
    pub rel_path: String,
    pub size: u64,
    pub from_cache: bool,
}

/// Callback de progression : (octets reçus, octets attendus ; 0 si inconnu).
pub type ProgressFn = Arc<dyn Fn(u64, u64) + Send + Sync>;

#[derive(Clone)]
pub struct DlOptions {
    pub attempts: u32,
    pub retry_delay: Duration,
    pub cancel: Arc<AtomicBool>,
    pub progress: Option<ProgressFn>,
}

impl Default for DlOptions {
    fn default() -> Self {
        Self {
            attempts: 3,
            retry_delay: Duration::from_millis(500),
            cancel: Arc::new(AtomicBool::new(false)),
            progress: None,
        }
    }
}

/// Clients HTTP partagés : réutilisent les connexions (pas de nouveau handshake TLS par fichier).
fn build_client(follow_redirects: bool) -> reqwest::Client {
    super::http::download_client(follow_redirects)
}

fn shared_client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| build_client(true))
}

fn shared_client_no_redirect() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| build_client(false))
}

fn net(e: impl std::fmt::Display) -> Error {
    Error::Network(e.to_string())
}

// ---------- SHA-1 minimal ----------

mod aliases;
mod download;
mod place;
mod sha1;

use aliases::*;
pub use download::*;
pub use place::*;
use sha1::*;

#[cfg(test)]
mod tests;
