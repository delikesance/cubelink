//! Autorisation des pairs, limites de service et index des fichiers servables.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use core_lib::manifest::validate_manifest;
use core_lib::types::{Manifest, Result};

/// Décide si un pair a le droit de demander des fichiers (seuls les amis acceptés).
/// `FriendsDb` en fournira l'implémentation.
pub trait PeerAuthorizer: Send + Sync {
    fn is_allowed(&self, public_key: &str) -> bool;

    /// Appelé quand une ressource est réellement servie à ce pair (manifeste écrit, fichier autorisé) : `is_allowed`
    /// reste un simple test, sans effet de bord.
    fn admitted(&self, _public_key: &str) {}

    /// Raison du refus quand `is_allowed` est faux (annoncée à l'invité) : par défaut « pas ami ».
    fn denial(&self, _public_key: &str) -> crate::reach::Reach {
        crate::reach::Reach::NotFriend
    }
}

/// Autorise un ensemble fixe de clés (tests, et usage simple).
#[derive(Debug, Clone, Default)]
pub struct AllowList(pub Vec<String>);

impl PeerAuthorizer for AllowList {
    fn is_allowed(&self, public_key: &str) -> bool {
        self.0.iter().any(|k| k == public_key)
    }
}

/// Limites côté hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServeLimits {
    /// Taille maximale d'un fichier servi.
    pub max_file_bytes: u64,
    /// Volume total maximal servi à un même pair pendant une session (voir [`Host::begin_session`]). Une reprise ou une
    /// nouvelle demande du même fichier ne le recompte pas.
    pub max_total_bytes_per_peer: u64,
    /// Requêtes simultanées maximales par pair.
    pub max_concurrent_per_peer: usize,
}

impl Default for ServeLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 2 * 1024 * 1024 * 1024,
            max_total_bytes_per_peer: 20 * 1024 * 1024 * 1024,
            // L'invité en demande 4 à la fois ; marge pour une requête arrivée juste avant la fin de la précédente
            // (connexion réutilisée, pas de poignée de main entre deux fichiers).
            max_concurrent_per_peer: 8,
        }
    }
}

/// Un fichier servable : chemin local (choisi par l'hôte) et taille du manifeste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedFile {
    pub path: PathBuf,
    pub size: u64,
}

/// Table sha256 -> fichier du `game_dir`, construite UNIQUEMENT depuis un manifeste validé.
#[derive(Debug, Clone, Default)]
pub struct ServeIndex {
    files: HashMap<String, ServedFile>,
}

impl ServeIndex {
    /// Valide le manifeste puis associe chaque sha256 à son fichier du `game_dir`.
    pub fn from_manifest(manifest: &Manifest, game_dir: &Path) -> Result<Self> {
        Self::from_manifest_with(manifest, |rel| game_dir.join(rel))
    }

    /// Comme [`Self::from_manifest`], avec le chemin local de chaque fichier choisi par `resolve`
    /// (ex. instantané des configs, jars lus dans le jeu).
    pub fn from_manifest_with(manifest: &Manifest, resolve: impl Fn(&str) -> PathBuf) -> Result<Self> {
        validate_manifest(manifest)?;
        let mut files = HashMap::new();
        for f in &manifest.files {
            files.entry(f.sha256.clone()).or_insert_with(|| ServedFile { path: resolve(&f.path), size: f.size });
        }
        Ok(Self { files })
    }

    pub fn get(&self, sha256: &str) -> Option<&ServedFile> {
        self.files.get(sha256)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}
