//! Tâche I4 : import d'un modpack Modrinth `.mrpack` (zip).
//!
//! Flux : lecture de `modrinth.index.json` -> validation complète (chemins, hôtes, zip) AVANT toute
//! création -> création de l'instance -> téléchargement via le magasin (`fetch_into_store`, URLs de
//! repli dans l'ordre, concurrence bornée) -> placement dans l'instance -> extraction de
//! `overrides/` puis `client-overrides/`. Tout échec après la création supprime l'instance
//! (rollback) et relâche les références prises dans le magasin.
//!
//! Limite d'API : `install_to_instance` n'écrit que sous `mods/` ; pour les autres chemins du pack
//! (config, resourcepacks...) on appelle directement `link_into` puis `add_ref`.

const INDEX_NAME: &str = "modrinth.index.json";
pub(crate) const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
/// Dossiers autorisés pour les fichiers listés dans l'index.
const FILE_DIRS: &[&str] = &["mods", "config", "resourcepacks", "shaderpacks", "datapacks", "defaultconfigs", "kubejs"];
/// Extensions exécutables refusées (fichiers du pack et overrides).
const DANGEROUS_EXT: &[&str] = &["exe", "bat", "cmd", "dll", "ps1", "com", "scr", "msi", "vbs", "lnk", "sh"];
const DEFAULT_HOSTS: &[&str] = &["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

mod index;
mod overrides;
mod plain;
mod run;
mod types;
mod validate;

pub use index::*;
pub(crate) use overrides::*;
pub use plain::*;
pub use run::*;
pub use types::*;
pub use validate::*;

#[cfg(test)]
mod tests;
