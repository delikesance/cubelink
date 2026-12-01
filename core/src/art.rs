//! Illustrations d'une instance de modpack : icône, captures, couleur, auteur, résumé.
//!
//! Les fichiers vivent dans `<instance>/art/` (hors `minecraft/`, donc jamais partagés comme mods).
//! La récupération en ligne est « au mieux » : rien ici ne doit jamais faire échouer une installation.
//! Les noms de fichiers sont générés (`icon.<ext>`, `shot-N.<ext>`), jamais dérivés d'une URL.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{FutureExt, StreamExt};
use tokio::time::{timeout_at, Instant};

use crate::browse::{BrowseSource, Providers};
use crate::instance::InstanceStore;
use crate::providers::curseforge_api::{self as cfapi};
use crate::providers::http;
use crate::providers::modrinth_api::SearchFilters;
use crate::types::{Error, Instance, InstanceArt, Result};

mod download;
mod remote;
mod fetch;
mod stage;
mod lookup;
mod local_image;
mod description;
#[cfg(test)]
mod tests_description;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_apply;
#[cfg(test)]
mod tests_image;
#[cfg(test)]
mod tests_lookup;

pub use download::{sniff};
pub use fetch::{fetch_art};
pub use stage::{apply_art, try_apply_art};
pub use lookup::{lookup_modpack, lookup_and_apply};
pub use local_image::{THUMB_MAX_PX, data_url, make_thumbnail, image_data_url, image_data_url_sized, set_custom_image};
pub use description::{sanitize_description, fetch_description, instance_description};

/// Hôtes d'images autorisés (HTTPS obligatoire). Le loopback n'est admis qu'avec `allow_loopback`.
pub const ART_HOSTS: &[&str] =
    &["cdn.modrinth.com", "media.forgecdn.net", "edge.forgecdn.net", "mediafilez.forgecdn.net", "cdn.forgecdn.net"];
/// Taille maximale d'une image téléchargée.
pub const MAX_IMAGE_BYTES: u64 = 12 * 1024 * 1024;
/// Taille maximale d'une image choisie par l'utilisateur.
pub const MAX_LOCAL_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_SCREENSHOTS: usize = 6;
/// Durée maximale de toute la récupération d'art d'une installation. À l'échéance, on applique ce qui est
/// arrivé (icône, captures déjà reçues) au lieu de tout jeter.
const FETCH_BUDGET: Duration = Duration::from_secs(60);
/// Nombre de captures téléchargées en même temps.
const SHOT_PARALLELISM: usize = 3;
/// Âge au-delà duquel un dossier `art.tmp*` est un reste d'un arrêt brutal (bien plus que `FETCH_BUDGET`).
const STALE_STAGE: Duration = Duration::from_secs(3600);

fn invalid(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}
