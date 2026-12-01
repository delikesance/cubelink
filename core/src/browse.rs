//! « Parcourir » : recherche et installation depuis CurseForge et Modrinth.
//!
//! - `search` / `versions` interrogent l'API de la source choisie et renvoient des types communs.
//! - `install_content` installe un mod / resourcepack / shader dans une instance (dépendances obligatoires
//!   comprises) via le magasin adressé par contenu ; tout est téléchargé et vérifié AVANT de toucher à l'instance.
//! - `fetch_modpack` télécharge le fichier d'un modpack (le flux d'import existant crée ensuite l'instance).
//!
//! Sécurité : URLs `https` vers des hôtes autorisés (CDN Modrinth / CurseForge, GitHub), noms de fichiers
//! stricts, extension imposée par le type, hashes vérifiés quand la source en fournit.

pub const MODRINTH_HOSTS: &[&str] =
    &["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "objects.githubusercontent.com"];
pub const CURSEFORGE_HOSTS: &[&str] = &["edge.forgecdn.net", "mediafilez.forgecdn.net"];
/// Nombre maximal de fichiers (dépendances comprises) installés en une fois.
const MAX_FILES: usize = 40;

mod install;
mod modpack;
mod plan;
mod search;
mod types;
mod validate;

pub use install::*;
pub use modpack::*;
pub(crate) use plan::*;
pub use search::*;
pub use types::*;
pub(crate) use validate::*;

#[cfg(test)]
mod tests;
