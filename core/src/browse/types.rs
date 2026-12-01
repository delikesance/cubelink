//! Types de la recherche et de l'installation : source, genre, requêtes et rapports.

use crate::providers::curseforge_api::{self as cfapi, CfApi};
use crate::providers::modrinth_api::ModrinthClient;
use crate::types::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum BrowseSource {
    Curseforge,
    Modrinth,
}

impl BrowseSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Curseforge => "curseforge",
            Self::Modrinth => "modrinth",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "curseforge" => Ok(Self::Curseforge),
            "modrinth" => Ok(Self::Modrinth),
            _ => Err(Error::Invalid(format!("source inconnue : {s:?}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum BrowseKind {
    Modpack,
    Mod,
    Resourcepack,
    Shader,
}

impl BrowseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Modpack => "modpack",
            Self::Mod => "mod",
            Self::Resourcepack => "resourcepack",
            Self::Shader => "shader",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "modpack" => Ok(Self::Modpack),
            "mod" => Ok(Self::Mod),
            "resourcepack" => Ok(Self::Resourcepack),
            "shader" => Ok(Self::Shader),
            _ => Err(Error::Invalid(format!("type de contenu inconnu : {s:?}"))),
        }
    }

    /// Dossier de jeu (hors modpack) et extension imposée.
    pub(super) fn dir_and_ext(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Mod => Some(("mods", ".jar")),
            Self::Resourcepack => Some(("resourcepacks", ".zip")),
            Self::Shader => Some(("shaderpacks", ".zip")),
            Self::Modpack => None,
        }
    }

    /// Le loader n'a de sens que pour les mods et les modpacks.
    pub(super) fn uses_loader(self) -> bool {
        matches!(self, Self::Mod | Self::Modpack)
    }

    pub(super) fn cf_class(self) -> u32 {
        match self {
            Self::Modpack => cfapi::CLASS_MODPACK,
            Self::Mod => cfapi::CLASS_MOD,
            Self::Resourcepack => cfapi::CLASS_RESOURCEPACK,
            Self::Shader => cfapi::CLASS_SHADER,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BrowseQuery {
    pub source: BrowseSource,
    pub kind: BrowseKind,
    pub query: String,
    #[serde(default)]
    pub minecraft: Option<String>,
    #[serde(default)]
    pub loader: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BrowseHit {
    pub source: BrowseSource,
    pub id: String,
    pub kind: BrowseKind,
    pub name: String,
    pub summary: String,
    pub author: String,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub page_url: String,
    pub downloadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BrowsePage {
    pub hits: Vec<BrowseHit>,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BrowseVersion {
    pub id: String,
    pub name: String,
    pub minecraft: Vec<String>,
    pub loaders: Vec<String>,
    pub published: String,
    pub downloadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BrowseInstallInput {
    pub source: BrowseSource,
    pub id: String,
    pub kind: BrowseKind,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub instance_id: Option<String>,
    /// Modpack : RAM de la nouvelle instance (`None` ou 0 : « Par défaut », valeur globale).
    #[serde(default)]
    pub ram_mb: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstallReport {
    pub installed: Vec<String>,
    pub missing: Vec<String>,
    /// Jars du même mod (sans provenance commune : modpack, ajout manuel…) mis de côté dans `mods/.cubelink-backup`.
    pub replaced: Vec<String>,
}

/// Clients des deux sources. `allow_loopback` (tests) autorise `http(s)://127.0.0.1|localhost` pour les téléchargements.
pub struct Providers {
    pub modrinth: ModrinthClient,
    pub cf: CfApi,
    pub allow_loopback: bool,
}

/// Progression : (fichiers terminés, fichiers à installer, libellé).
pub type ProgressCb<'a> = &'a (dyn Fn(u32, u32, &str) + Send + Sync);
