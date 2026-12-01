//! Types de l'index `.mrpack`, options d'import et provenance des fichiers.

use super::*;
use crate::mods::Provenance;
use crate::providers::modrinth_dl::DlOptions;
use crate::types::LoaderSpec;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Default)]
pub struct MrpackEnv {
    pub client: Option<String>,
    pub server: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpackFile {
    pub path: String,
    pub sha1: String,
    pub sha512: String,
    pub downloads: Vec<String>,
    pub file_size: u64,
    pub env: Option<MrpackEnv>,
    /// Sans hash de référence (CurseForge sans clé) : un échec de téléchargement n'est pas fatal.
    pub unverified: bool,
    /// Fichier CurseForge : un échec de téléchargement n'est pas fatal (le mod est listé comme manquant).
    pub tolerant: bool,
    /// Projet d'origine (Modrinth : déduit de l'URL du CDN ; CurseForge : `projectID` du manifeste).
    /// Sert à renseigner `.cubelink-mods.json` pour les jars posés sous `mods/`.
    pub provenance: Option<Provenance>,
}

/// Projet Modrinth d'un fichier d'index, déduit de son URL de téléchargement.
/// Le CDN officiel sert `https://cdn.modrinth.com/data/<project_id>/versions/<version>/<fichier>` : l'identifiant est
/// celui que renvoie l'API, sans requête réseau. Hôte exact et identifiant strictement validés : une provenance fausse
/// ferait supprimer les jars d'un autre projet par `remove_old_versions`. Autre hôte (GitHub...) : aucune provenance.
pub(super) fn modrinth_project_from_url(urls: &[String]) -> Option<Provenance> {
    urls.iter().find_map(|u| {
        let url = reqwest::Url::parse(u).ok()?;
        if url.scheme() != "https" || url.host_str() != Some("cdn.modrinth.com") || url.port().is_some() {
            return None;
        }
        let mut seg = url.path_segments()?;
        let (data, id, versions) = (seg.next()?, seg.next()?, seg.next()?);
        let valid = (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
        (data == "data" && versions == "versions" && valid)
            .then(|| Provenance { source: "modrinth".into(), id: id.to_string() })
    })
}

/// Nom du jar si `path` est de la forme `mods/<nom>.jar` (un seul niveau).
pub(crate) fn mod_jar_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix("mods/")?;
    (!name.contains('/') && name.to_ascii_lowercase().ends_with(".jar")).then_some(name)
}

impl MrpackFile {
    pub(crate) fn client_unsupported(&self) -> bool {
        self.env.as_ref().and_then(|e| e.client.as_deref()) == Some("unsupported")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpackIndex {
    pub name: String,
    pub version_id: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub files: Vec<MrpackFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawIndex {
    pub(super) format_version: u32,
    #[serde(default)]
    pub(super) game: Option<String>,
    #[serde(default)]
    pub(super) version_id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) files: Vec<RawFile>,
    pub(super) dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawFile {
    pub(super) path: String,
    #[serde(default)]
    pub(super) hashes: RawHashes,
    #[serde(default)]
    pub(super) downloads: Vec<String>,
    #[serde(default)]
    pub(super) file_size: u64,
    #[serde(default)]
    pub(super) env: Option<MrpackEnv>,
}

#[derive(Deserialize, Default)]
pub(super) struct RawHashes {
    #[serde(default)]
    pub(super) sha1: String,
    #[serde(default)]
    pub(super) sha512: String,
}

/// Callback de progression : (fichiers terminés, fichiers à installer).
pub type FilesProgress = Arc<dyn Fn(u32, u32) + Send + Sync>;

#[derive(Clone)]
pub struct ImportOptions {
    /// Hôtes de téléchargement autorisés (comparaison exacte, sans port).
    pub allowed_hosts: Vec<String>,
    /// Autorise `http://` (tests uniquement). Par défaut seul `https://` est accepté.
    pub allow_http: bool,
    pub concurrency: usize,
    pub ram_mb: u32,
    /// Taille décompressée totale maximale des overrides.
    pub max_total_bytes: u64,
    /// Ratio décompressé/compressé maximal d'une entrée (vérifié au-delà de 1 Mio).
    pub max_ratio: u64,
    pub dl: DlOptions,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            allowed_hosts: DEFAULT_HOSTS.iter().map(|s| s.to_string()).collect(),
            allow_http: false,
            concurrency: 4,
            ram_mb: 4096,
            max_total_bytes: 2 * 1024 * 1024 * 1024,
            max_ratio: 200,
            dl: DlOptions::default(),
        }
    }
}
