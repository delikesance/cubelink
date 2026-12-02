//! Résultats et options de publication et de rapatriement.

use std::sync::Arc;

use iroh_blobs::Hash;

use super::{SyncError, DEFAULT_MAX_TOTAL, FREE_RESERVE, GROWTH_FACTOR, GROWTH_SLACK};
use crate::hearth::version::BlobHash;

/// Fichier importé (ou réutilisé) : l'étiquette temporaire le protège du ramasse-miettes jusqu'à la collection.
pub(super) struct ImportedFile {
    pub(super) rel: String,
    pub(super) hash: Hash,
    pub(super) size: u64,
    pub(super) fresh: bool,
    pub(super) tag: iroh_blobs::api::TempTag,
}

/// Résultat de [`WorldStore::publish_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedWorld {
    /// Racine de la collection (à mettre dans `VersionHeader::collection`).
    pub collection: BlobHash,
    /// Somme des tailles des fichiers (à mettre dans `VersionHeader::total_size`).
    pub total_size: u64,
    /// Nombre de fichiers de la collection.
    pub files: usize,
    /// Fichiers réellement relus et importés (les autres étaient inchangés).
    pub imported: usize,
    /// Fichiers ignorés parce qu'exécutables (jamais publiés).
    pub skipped_unsafe: Vec<String>,
}

/// Résultat de [`WorldStore::fetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchReport {
    pub files: usize,
    /// Fichiers qu'il manquait avant le rapatriement.
    pub missing_files: usize,
    /// Octets reçus du réseau (liste des hachages, noms et fichiers manquants).
    pub downloaded_bytes: u64,
    pub total_size: u64,
}

/// Options de [`WorldStore::fetch`].
#[derive(Clone)]
pub struct FetchOptions {
    /// Taille totale maximale acceptée (en plus de la taille signée de la version).
    pub max_total: u64,
    /// Appelé avec le nombre d'octets reçus depuis le début (monotone, au plus quelques fois par seconde).
    pub on_progress: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    /// Taille de la version précédente (le parent de celle qu'on rapatrie), si on la connaît : au-delà de
    /// `GROWTH_FACTOR × précédente + GROWTH_SLACK`, la version est refusée tant que `confirmed` est faux.
    pub previous_total: Option<u64>,
    /// Une personne a confirmé le téléchargement malgré la taille (jamais pour l'espace disque).
    pub confirmed: bool,
    /// Espace libre mesuré sur le disque du magasin, s'il l'est : il doit rester `FREE_RESERVE` après le rapatriement.
    pub free_bytes: Option<u64>,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            max_total: DEFAULT_MAX_TOTAL,
            on_progress: None,
            previous_total: None,
            confirmed: false,
            free_bytes: None,
        }
    }
}

/// Garde-fous d'une version annoncée par un pair, avant tout octet reçu : croissance démesurée (confirmation
/// nécessaire) et espace disque (jamais contournable). Une grande `total_size` ne coûte à l'émetteur que sa signature.
pub fn check_incoming(expected_total: u64, opts: &FetchOptions) -> Result<(), SyncError> {
    if expected_total > opts.max_total {
        return Err(SyncError::TooLarge(expected_total));
    }
    if let Some(free) = opts.free_bytes {
        let need = expected_total.saturating_add(FREE_RESERVE);
        if free < need {
            return Err(SyncError::NoSpace { need, free });
        }
    }
    if let Some(previous) = opts.previous_total {
        let allowed = previous.saturating_mul(GROWTH_FACTOR).saturating_add(GROWTH_SLACK);
        if !opts.confirmed && expected_total > allowed {
            return Err(SyncError::Oversize { expected: expected_total, previous });
        }
    }
    Ok(())
}
