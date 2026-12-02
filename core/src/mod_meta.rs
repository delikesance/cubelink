//! Métadonnées d'un mod lues dans son `.jar` (hors ligne) : identifiant, version, dépendances, jars imbriqués.
//!
//! Formats : `fabric.mod.json`, `quilt.mod.json`, `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`, `mcmod.info`.
//! Jars imbriqués : `jars` (Fabric / Quilt) et `META-INF/jarjar/metadata.json` (Forge / NeoForge), sur deux niveaux.
//! Cache mémoire par chemin + empreinte (taille, date).

/// Descripteurs de métadonnées lus au plus à cette taille.
const MAX_META_BYTES: u64 = 1024 * 1024;
/// Jar imbriqué lu en mémoire au plus à cette taille.
const MAX_NESTED_BYTES: u64 = 8 * 1024 * 1024;
/// Nombre maximal de jars imbriqués ouverts pour un jar racine.
const MAX_NESTED_JARS: u32 = 128;
/// Niveaux d'imbrication suivis (Fabric API : racine -> modules).
const NESTED_DEPTH: u32 = 2;

mod cache;
mod formats;
mod scan;
mod types;

pub use cache::*;
use formats::*;
use scan::*;
pub use types::*;

#[cfg(test)]
pub(crate) mod tests;
