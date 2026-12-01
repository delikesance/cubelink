//! Tâche N9 : manifeste hôte d'une instance (version, loader, fichiers partagés + SHA-256).
//!
//! Côté hôte : `build_manifest`. Côté invité : `validate_manifest` (le manifeste reçu est hostile
//! par défaut). `manifest_hash` donne l'empreinte d'une sérialisation canonique.

/// Nombre maximal de fichiers d'un manifeste.
pub const MAX_FILES: usize = 10_000;
/// Taille maximale plausible d'un fichier (16 Gio).
pub const MAX_FILE_SIZE: u64 = 16 * 1024 * 1024 * 1024;
/// Taille maximale cumulée plausible (256 Gio).
pub const MAX_TOTAL_SIZE: u64 = 256 * 1024 * 1024 * 1024;
/// Préfixes autorisés (côté invité). `kubejs` : scripts et ressources des modpacks (objets, recettes) ; sans eux le
/// serveur envoie des registres inconnus du client (« unknown keys »). `defaultconfigs` : réglages par défaut du pack.
pub const ALLOWED_PREFIXES: [&str; 6] = ["mods", "config", "resourcepacks", "shaderpacks", "kubejs", "defaultconfigs"];
/// Sous-dossiers générés localement, jamais partagés (exports et typages de KubeJS/ProbeJS, parfois énormes).
const GENERATED_DIRS: [&str; 2] = ["kubejs/exported/", "kubejs/probe/"];

const CHUNK: usize = 1024 * 1024;
/// Fragments de nom de fichier jamais partagés (jetons, identifiants).
const SECRET_HINTS: [&str; 6] = ["token", "credential", "secret", "password", "launcher_profiles", "accounts.json"];

/// Options de génération.
#[derive(Debug, Clone, Default)]
pub struct ManifestOptions {
    pub include_config: bool,
    pub include_resourcepacks: bool,
    pub include_shaderpacks: bool,
    /// Version Java déclarée par le JSON de version Mojang, si connue (sinon table de `java.rs`).
    pub declared_java_major: Option<u32>,
}

/// Fichiers ignorés : (chemin relatif ou nom, raison).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManifestReport {
    pub skipped: Vec<(String, String)>,
}

/// Progression du hachage.
#[derive(Debug, Clone)]
pub struct ManifestProgress<'a> {
    pub path: &'a str,
    /// Octets lus du fichier courant.
    pub file_bytes: u64,
    /// Octets lus au total.
    pub total_bytes: u64,
    /// Fichiers terminés (le courant exclu tant que `file_done` est faux).
    pub files_done: usize,
    pub files_total: usize,
    pub file_done: bool,
}

mod build;
mod canonical;
mod validate;
mod walk;

pub use build::*;
pub use canonical::*;
pub use validate::*;
use walk::*;

#[cfg(test)]
mod tests;
