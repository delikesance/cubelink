//! « Parcourir » : recherche et installation depuis CurseForge et Modrinth.
//!
//! - `search` / `versions` interrogent l'API de la source choisie et renvoient des types communs.
//! - `install_content` installe un mod / resourcepack / shader dans une instance (dépendances obligatoires
//!   comprises) via le magasin adressé par contenu ; tout est téléchargé et vérifié AVANT de toucher à l'instance.
//! - `fetch_modpack` télécharge le fichier d'un modpack (le flux d'import existant crée ensuite l'instance).
//!
//! Sécurité : URLs `https` vers des hôtes autorisés (CDN Modrinth / CurseForge, GitHub), noms de fichiers
//! stricts, extension imposée par le type, hashes vérifiés quand la source en fournit.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::mod_fix;
use crate::mods::{self, Provenance};
use crate::providers::curseforge::MAX_FILE_BYTES;
use crate::providers::curseforge_api::{self as cfapi, CfApi, CfFile};
use crate::providers::modrinth_api::{FileHashes, ModrinthClient, SearchFilters, Version, VersionFile};
use crate::providers::modrinth_dl::{fetch_into_store, fetch_into_store_unverified, DlOptions};
use crate::store::index::StoreIndex;
use crate::store::link::link_into;
use crate::types::{Error, Instance, Loader, PackOrigin, Result};

pub const MODRINTH_HOSTS: &[&str] =
    &["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "objects.githubusercontent.com"];
pub const CURSEFORGE_HOSTS: &[&str] = &["edge.forgecdn.net", "mediafilez.forgecdn.net"];
/// Nombre maximal de fichiers (dépendances comprises) installés en une fois.
const MAX_FILES: usize = 40;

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
    fn dir_and_ext(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Mod => Some(("mods", ".jar")),
            Self::Resourcepack => Some(("resourcepacks", ".zip")),
            Self::Shader => Some(("shaderpacks", ".zip")),
            Self::Modpack => None,
        }
    }

    /// Le loader n'a de sens que pour les mods et les modpacks.
    fn uses_loader(self) -> bool {
        matches!(self, Self::Mod | Self::Modpack)
    }

    fn cf_class(self) -> u32 {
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

fn invalid(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

// ---------- Validation ----------

fn parse_loader(s: Option<&str>) -> Result<Option<Loader>> {
    match s.map(str::trim) {
        None | Some("") | Some("vanilla") => Ok(None),
        Some("fabric") => Ok(Some(Loader::Fabric)),
        Some("quilt") => Ok(Some(Loader::Quilt)),
        Some("forge") => Ok(Some(Loader::Forge)),
        Some("neoforge") => Ok(Some(Loader::NeoForge)),
        Some(o) => Err(invalid(format!("loader inconnu : {o:?}"))),
    }
}

pub(crate) fn safe_token(s: &str, what: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 64
        || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    {
        return Err(invalid(format!("{what} invalide")));
    }
    Ok(())
}

fn clean_minecraft(m: Option<&str>) -> Result<Option<String>> {
    match m.map(str::trim).filter(|m| !m.is_empty()) {
        Some(v) => safe_token(v, "version de Minecraft").map(|_| Some(v.to_string())),
        None => Ok(None),
    }
}

fn clean_sort(s: Option<&str>) -> Result<Option<&'static str>> {
    match s {
        None | Some("") => Ok(None),
        Some("relevance") => Ok(Some("relevance")),
        Some("downloads") => Ok(Some("downloads")),
        Some("updated") => Ok(Some("updated")),
        Some(o) => Err(invalid(format!("tri inconnu : {o:?}"))),
    }
}

/// Loaders acceptés pour un loader d'instance (Quilt exécute aussi les mods Fabric). Vide : tout.
pub(crate) fn accepted(l: Option<Loader>) -> Vec<&'static str> {
    match l {
        None | Some(Loader::Vanilla) => vec![],
        Some(Loader::Quilt) => vec!["quilt", "fabric"],
        Some(Loader::Fabric) => vec!["fabric"],
        Some(Loader::Forge) => vec!["forge"],
        Some(Loader::NeoForge) => vec!["neoforge"],
    }
}

fn loader_ok(loaders: &[String], acc: &[&str]) -> bool {
    acc.is_empty() || loaders.is_empty() || loaders.iter().any(|l| acc.contains(&l.to_ascii_lowercase().as_str()))
}

fn mc_ok(versions: &[String], mc: Option<&str>) -> bool {
    mc.is_none_or(|m| versions.is_empty() || versions.iter().any(|v| v == m))
}

/// Loaders envoyés au catalogue pour une recherche. Pour les mods : tous les loaders acceptés
/// (Quilt exécute aussi les mods Fabric, donc OU Quilt/Fabric). Pour les modpacks : le loader
/// exact seulement (le pack crée sa propre instance, rien ne justifie d'élargir).
fn search_loaders(kind: BrowseKind, loader: Option<Loader>) -> Vec<&'static str> {
    let mut acc = accepted(loader);
    if kind != BrowseKind::Mod {
        acc.truncate(1); // le loader exact est toujours en tête de `accepted`
    }
    acc
}

/// Filtre loader pour les requêtes serveur : seulement s'il n'y a qu'un loader accepté.
fn server_loader(acc: &[&str], l: Option<Loader>) -> Option<Loader> {
    if acc.len() == 1 {
        l
    } else {
        None
    }
}

pub(crate) fn check_url(url: &str, source: BrowseSource, allow_loopback: bool) -> Result<()> {
    let u = url::Url::parse(url).map_err(|_| invalid("URL de téléchargement invalide"))?;
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if u.username() != "" || u.password().is_some() {
        return Err(invalid("URL de téléchargement refusée"));
    }
    let loop_ok = allow_loopback
        && matches!(u.scheme(), "http" | "https")
        && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]");
    if loop_ok {
        return Ok(());
    }
    let hosts = match source {
        BrowseSource::Modrinth => MODRINTH_HOSTS,
        BrowseSource::Curseforge => CURSEFORGE_HOSTS,
    };
    if u.scheme() != "https" || !hosts.contains(&host.as_str()) {
        return Err(invalid(format!("hôte de téléchargement non autorisé ({host})")));
    }
    Ok(())
}

// ---------- Recherche ----------

pub async fn search(p: &Providers, q: &BrowseQuery) -> Result<BrowsePage> {
    let limit = q.limit.clamp(1, 50);
    let loader = if q.kind.uses_loader() { parse_loader(q.loader.as_deref())? } else { None };
    let mc = clean_minecraft(q.minecraft.as_deref())?;
    let sort = clean_sort(q.sort.as_deref())?;
    let query = q.query.trim();
    if query.chars().count() > 200 {
        return Err(invalid("recherche trop longue"));
    }
    let acc = search_loaders(q.kind, loader);
    match q.source {
        BrowseSource::Modrinth => {
            let f = SearchFilters {
                minecraft_version: mc,
                loaders: acc.iter().map(|s| s.to_string()).collect(),
                project_type: Some(q.kind.as_str().to_string()),
                limit: Some(limit),
                offset: Some(q.offset),
                sort: sort.map(str::to_string),
            };
            let r = p.modrinth.search(query, &f).await?;
            let hits = r
                .hits
                .into_iter()
                .map(|h| BrowseHit {
                    source: BrowseSource::Modrinth,
                    page_url: format!(
                        "https://modrinth.com/{}/{}",
                        q.kind.as_str(),
                        if h.slug.is_empty() { &h.project_id } else { &h.slug }
                    ),
                    id: h.project_id,
                    kind: q.kind,
                    name: h.title,
                    summary: h.description,
                    author: h.author,
                    icon_url: h.icon_url.filter(|u| !u.is_empty()),
                    downloads: h.downloads,
                    downloadable: true,
                })
                .collect();
            Ok(BrowsePage { hits, total: r.total_hits.min(u32::MAX as u64) as u32 })
        }
        BrowseSource::Curseforge => {
            // CurseForge n'accepte qu'un `modLoaderType` : sans filtre quand plusieurs loaders sont
            // acceptés (Quilt), comme pour les versions. Les résultats incluent alors du bruit
            // Forge/NeoForge, rejeté à l'installation (`loader_ok`). Deux requêtes fusionnées
            // fausseraient `total` et la pagination.
            let r =
                p.cf.search(
                    q.kind.cf_class(),
                    query,
                    mc.as_deref(),
                    server_loader(&acc, loader).and_then(cfapi::loader_type),
                    cfapi::sort_field(sort),
                    q.offset,
                    limit,
                )
                .await?;
            let total = r.pagination.map_or(r.data.len() as u64, |p| p.total_count).min(u32::MAX as u64) as u32;
            let hits = r
                .data
                .into_iter()
                .map(|m| BrowseHit {
                    source: BrowseSource::Curseforge,
                    page_url: m
                        .links
                        .and_then(|l| l.website_url)
                        .filter(|u| u.starts_with("https://"))
                        .unwrap_or_else(|| "https://www.curseforge.com/minecraft".to_string()),
                    id: m.id.to_string(),
                    kind: q.kind,
                    name: m.name,
                    summary: m.summary,
                    author: m.authors.into_iter().next().map(|a| a.name).unwrap_or_default(),
                    icon_url: m
                        .logo
                        .and_then(|l| l.thumbnail_url.or(l.url))
                        .filter(|u| u.starts_with("https://") || u.starts_with("http://")),
                    downloads: m.download_count.max(0.0) as u64,
                    downloadable: m.allow_mod_distribution != Some(false),
                })
                .collect();
            Ok(BrowsePage { hits, total })
        }
    }
}

// ---------- Versions ----------

fn parse_id(id: &str) -> Result<u64> {
    id.trim().parse::<u64>().map_err(|_| invalid("identifiant CurseForge invalide"))
}

pub(crate) async fn modrinth_versions(
    p: &Providers,
    id: &str,
    kind: BrowseKind,
    mc: Option<&str>,
    loader: Option<Loader>,
) -> Result<Vec<Version>> {
    safe_token(id, "identifiant Modrinth")?;
    let loader = if kind.uses_loader() { loader } else { None };
    let acc = accepted(loader);
    let mut v = p.modrinth.project_versions(id, mc, server_loader(&acc, loader)).await?;
    v.retain(|x| mc_ok(&x.game_versions, mc) && loader_ok(&x.loaders, &acc));
    v.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(v)
}

pub(crate) async fn cf_versions(
    p: &Providers,
    id: &str,
    kind: BrowseKind,
    mc: Option<&str>,
    loader: Option<Loader>,
) -> Result<Vec<CfFile>> {
    let loader = if kind.uses_loader() { loader } else { None };
    let acc = accepted(loader);
    let mut v = p.cf.mod_files(parse_id(id)?, mc, server_loader(&acc, loader).and_then(cfapi::loader_type)).await?;
    v.retain(|x| mc_ok(&x.minecraft_versions(), mc) && loader_ok(&x.loaders(), &acc));
    Ok(v)
}

pub async fn versions(
    p: &Providers,
    source: &str,
    id: &str,
    kind: &str,
    minecraft: Option<&str>,
    loader: Option<&str>,
) -> Result<Vec<BrowseVersion>> {
    let (source, kind) = (BrowseSource::parse(source)?, BrowseKind::parse(kind)?);
    let loader = parse_loader(loader)?;
    let mc = clean_minecraft(minecraft)?;
    Ok(match source {
        BrowseSource::Modrinth => modrinth_versions(p, id, kind, mc.as_deref(), loader)
            .await?
            .into_iter()
            .map(|v| BrowseVersion {
                downloadable: !v.files.is_empty(),
                name: if v.name.trim().is_empty() { v.version_number.clone() } else { v.name.clone() },
                id: v.id,
                minecraft: v.game_versions,
                loaders: v.loaders,
                published: v.date_published,
            })
            .collect(),
        BrowseSource::Curseforge => cf_versions(p, id, kind, mc.as_deref(), loader)
            .await?
            .into_iter()
            .map(|f| BrowseVersion {
                downloadable: f.url().is_some(),
                name: if f.display_name.trim().is_empty() { f.file_name.clone() } else { f.display_name.clone() },
                minecraft: f.minecraft_versions(),
                loaders: f.loaders(),
                published: f.file_date.clone(),
                id: f.id.to_string(),
            })
            .collect(),
    })
}

// ---------- Plan d'installation ----------

#[derive(Debug, Clone)]
pub(crate) struct Planned {
    pub(crate) source: BrowseSource,
    pub(crate) project_id: String,
    /// Identifiant de la version (Modrinth) ou du fichier (CurseForge) choisi.
    pub(crate) version_id: String,
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) size: u64,
    pub(crate) sha1: String,
    pub(crate) sha512: String,
}

fn check_name(name: &str, ext: &str) -> Result<()> {
    mods::validate_file_name(name)?;
    if !name.to_ascii_lowercase().ends_with(ext) {
        return Err(invalid(format!("type de fichier inattendu ({name}) : {ext} attendu")));
    }
    Ok(())
}

pub(crate) fn plan_modrinth(p: &Providers, v: &Version, ext: &str) -> Result<Planned> {
    let f = v
        .files
        .iter()
        .find(|f| f.primary && f.filename.to_ascii_lowercase().ends_with(ext))
        .or_else(|| v.files.iter().find(|f| f.filename.to_ascii_lowercase().ends_with(ext)))
        .ok_or_else(|| Error::NotFound(format!("aucun fichier {ext} dans cette version")))?;
    check_name(&f.filename, ext)?;
    check_url(&f.url, BrowseSource::Modrinth, p.allow_loopback)?;
    Ok(Planned {
        source: BrowseSource::Modrinth,
        project_id: v.project_id.clone(),
        version_id: v.id.clone(),
        name: f.filename.clone(),
        url: f.url.clone(),
        size: f.size,
        sha1: f.hashes.sha1.to_ascii_lowercase(),
        sha512: f.hashes.sha512.to_ascii_lowercase(),
    })
}

const NOT_DOWNLOADABLE: &str = "ce fichier ne peut pas être téléchargé par Cubelink : l'auteur a désactivé la distribution par des applications tierces. Ouvre-le sur CurseForge.";

pub(crate) fn plan_cf(p: &Providers, f: &CfFile, mod_id: u64, ext: &str) -> Result<Planned> {
    let url = f.url().ok_or_else(|| invalid(NOT_DOWNLOADABLE))?;
    check_name(&f.file_name, ext)?;
    check_url(url, BrowseSource::Curseforge, p.allow_loopback)?;
    Ok(Planned {
        source: BrowseSource::Curseforge,
        project_id: if f.mod_id != 0 { f.mod_id } else { mod_id }.to_string(),
        version_id: f.id.to_string(),
        name: f.file_name.clone(),
        url: url.to_string(),
        size: f.file_length,
        sha1: f.sha1(),
        sha512: String::new(),
    })
}

/// Version choisie (ou la plus récente compatible) puis fichier à télécharger.
async fn plan_main(
    p: &Providers,
    input: &BrowseInstallInput,
    mc: Option<&str>,
    loader: Option<Loader>,
    ext: &str,
) -> Result<(Planned, Vec<DepRef>)> {
    let (mc, loader) = if input.kind == BrowseKind::Modpack { (None, None) } else { (mc, loader) };
    match input.source {
        BrowseSource::Modrinth => {
            let v = match input.version_id.as_deref() {
                Some(vid) => {
                    safe_token(vid, "identifiant de version")?;
                    p.modrinth.version(vid).await?
                }
                None => modrinth_versions(p, &input.id, input.kind, mc, loader)
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| no_compatible(mc, loader))?,
            };
            let deps = v
                .dependencies
                .iter()
                .filter(|d| d.dependency_type == "required")
                .map(|d| DepRef::Modrinth { project_id: d.project_id.clone(), version_id: d.version_id.clone() })
                .collect();
            Ok((plan_modrinth(p, &v, ext)?, deps))
        }
        BrowseSource::Curseforge => {
            let mod_id = parse_id(&input.id)?;
            let f = match input.version_id.as_deref() {
                Some(vid) => p.cf.file(mod_id, parse_id(vid)?).await?,
                None => cf_versions(p, &input.id, input.kind, mc, loader)
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| no_compatible(mc, loader))?,
            };
            let deps = f
                .dependencies
                .iter()
                .filter(|d| d.relation_type == cfapi::REL_REQUIRED)
                .map(|d| DepRef::Curseforge(d.mod_id))
                .collect();
            Ok((plan_cf(p, &f, mod_id, ext)?, deps))
        }
    }
}

pub(crate) fn no_compatible(mc: Option<&str>, loader: Option<Loader>) -> Error {
    let l = accepted(loader).join("/");
    Error::NotFound(format!(
        "aucune version compatible avec Minecraft {} ({})",
        mc.unwrap_or("?"),
        if l.is_empty() { "tout loader" } else { &l }
    ))
}

#[derive(Debug, Clone)]
enum DepRef {
    Modrinth { project_id: Option<String>, version_id: Option<String> },
    Curseforge(u64),
}

/// Dépendances obligatoires, de proche en proche (profondeur et nombre bornés). Les échecs vont dans `missing`.
async fn plan_deps(
    p: &Providers,
    first: Vec<DepRef>,
    mc: Option<&str>,
    loader: Option<Loader>,
    game_dir: &Path,
    seen: &mut HashSet<String>,
    missing: &mut Vec<String>,
) -> Vec<Planned> {
    let mut out = Vec::new();
    let mut queue: Vec<(DepRef, u32)> = first.into_iter().map(|d| (d, 0)).collect();
    while let Some((dep, depth)) = queue.pop() {
        if out.len() + seen.len() > MAX_FILES * 2 {
            break;
        }
        let (key, label) = match &dep {
            DepRef::Modrinth { project_id: Some(pid), .. } => {
                (format!("modrinth:{pid}"), format!("dépendance Modrinth {pid}"))
            }
            DepRef::Modrinth { version_id: Some(vid), .. } => {
                (format!("modrinth-v:{vid}"), format!("dépendance Modrinth (version {vid})"))
            }
            DepRef::Modrinth { .. } => continue,
            DepRef::Curseforge(id) => (format!("curseforge:{id}"), format!("dépendance CurseForge {id}")),
        };
        if !seen.insert(key) {
            continue;
        }
        let already = match &dep {
            DepRef::Modrinth { project_id: Some(pid), .. } => installed_project(game_dir, "modrinth", pid),
            DepRef::Curseforge(id) => installed_project(game_dir, "curseforge", &id.to_string()),
            _ => false,
        };
        if already {
            continue;
        }
        let r: Result<(Planned, Vec<DepRef>)> = async {
            match &dep {
                DepRef::Modrinth { project_id, version_id } => {
                    let v = match (version_id, project_id) {
                        (Some(vid), _) => p.modrinth.version(vid).await?,
                        (None, Some(pid)) => modrinth_versions(p, pid, BrowseKind::Mod, mc, loader)
                            .await?
                            .into_iter()
                            .next()
                            .ok_or_else(|| no_compatible(mc, loader))?,
                        _ => return Err(invalid("dépendance sans identifiant")),
                    };
                    let next = v
                        .dependencies
                        .iter()
                        .filter(|d| d.dependency_type == "required")
                        .map(|d| DepRef::Modrinth {
                            project_id: d.project_id.clone(),
                            version_id: d.version_id.clone(),
                        })
                        .collect();
                    Ok((plan_modrinth(p, &v, ".jar")?, next))
                }
                DepRef::Curseforge(id) => {
                    let f = cf_versions(p, &id.to_string(), BrowseKind::Mod, mc, loader)
                        .await?
                        .into_iter()
                        .next()
                        .ok_or_else(|| no_compatible(mc, loader))?;
                    let next = f
                        .dependencies
                        .iter()
                        .filter(|d| d.relation_type == cfapi::REL_REQUIRED)
                        .map(|d| DepRef::Curseforge(d.mod_id))
                        .collect();
                    Ok((plan_cf(p, &f, *id, ".jar")?, next))
                }
            }
        }
        .await;
        match r {
            Ok((pl, next)) => {
                if depth < 4 {
                    queue.extend(next.into_iter().map(|d| (d, depth + 1)));
                }
                out.push(pl);
            }
            Err(e) => {
                tracing::warn!("{label} non résolue : {e}");
                missing.push(label);
            }
        }
    }
    out
}

/// État « installé » d'un pack de ressources ou d'un shader dans l'instance (fichiers encore présents, d'après la provenance).
/// Modpack et mod : résultat vide (les mods passent par `mod_fix::check_content`).
pub fn installed_check(game_dir: &Path, kind: BrowseKind, source: BrowseSource, id: &str) -> mod_fix::ContentCheck {
    let mut out = mod_fix::ContentCheck::default();
    if let Some((dir, _)) = kind.dir_and_ext().filter(|_| kind != BrowseKind::Mod) {
        out.installed = mods::files_of_project_in(game_dir, dir, source.as_str(), id)
            .into_iter()
            .filter(|f| game_dir.join(dir).join(f).is_file())
            .collect();
    }
    out
}

pub(crate) fn installed_project(game_dir: &Path, source: &str, id: &str) -> bool {
    let dir = game_dir.join("mods");
    mods::files_of_project(game_dir, source, id)
        .iter()
        .any(|f| dir.join(f).is_file() || dir.join(format!("{f}.disabled")).is_file())
}

// ---------- Téléchargement ----------

pub(crate) async fn fetch(
    pl: &Planned,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
) -> Result<crate::providers::modrinth_dl::StoredObject> {
    if pl.sha1.is_empty() && pl.sha512.is_empty() {
        return fetch_into_store_unverified(&pl.url, MAX_FILE_BYTES, store_root, index, dl).await;
    }
    let vf = VersionFile {
        url: pl.url.clone(),
        filename: pl.name.clone(),
        primary: true,
        size: pl.size,
        hashes: FileHashes { sha1: pl.sha1.clone(), sha512: pl.sha512.clone() },
    };
    fetch_into_store(&vf, store_root, index, dl).await
}

/// Installe un mod / resourcepack / shader (et les dépendances obligatoires des mods) dans l'instance.
#[allow(clippy::too_many_arguments)]
pub async fn install_content(
    p: &Providers,
    input: &BrowseInstallInput,
    inst: &Instance,
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
    progress: ProgressCb<'_>,
) -> Result<InstallReport> {
    let (dir, ext) =
        input.kind.dir_and_ext().ok_or_else(|| invalid("un modpack s'installe dans une nouvelle instance"))?;
    let loader = Some(inst.loader.loader).filter(|l| *l != Loader::Vanilla);
    let mc = Some(inst.minecraft.as_str());
    let mut report = InstallReport::default();
    let (main, deps) = plan_main(p, input, mc, loader, ext).await?;
    if input.kind == BrowseKind::Mod {
        if let Some(pr) = mods::read_provenance(game_dir).get(&main.name) {
            if pr.source == "custom" {
                return Err(invalid(format!(
                    "un mod ajouté à la main porte déjà le nom {} : renomme-le ou supprime-le d'abord",
                    main.name
                )));
            }
        }
    }
    let mut files = vec![(main, false)];
    if input.kind == BrowseKind::Mod {
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(format!("{}:{}", input.source.as_str(), files[0].0.project_id));
        seen.insert(format!("{}:{}", input.source.as_str(), input.id));
        for d in plan_deps(p, deps, mc, loader, game_dir, &mut seen, &mut report.missing).await {
            if !files.iter().any(|(f, _)| f.name.eq_ignore_ascii_case(&d.name)) {
                files.push((d, true));
            }
        }
    }
    files.truncate(MAX_FILES);
    let total = files.len() as u32;
    progress(0, total, &files[0].0.name);
    // 1) tout télécharger (et vérifier) avant de modifier l'instance.
    let mut stored = Vec::with_capacity(files.len());
    for (i, (pl, _)) in files.iter().enumerate() {
        check_url(&pl.url, pl.source, p.allow_loopback)?;
        let o = fetch(pl, store_root, index, dl).await?;
        stored.push(o);
        progress(i as u32 + 1, total, &pl.name);
    }
    // 2) placer.
    let mods_dir = game_dir.join(dir);
    for ((pl, is_dep), obj) in files.iter().zip(&stored) {
        let exists = mods_dir.join(&pl.name).exists() || mods_dir.join(format!("{}.disabled", pl.name)).exists();
        if *is_dep && exists {
            continue; // dépendance déjà présente (ex. issue d'un modpack) : on n'y touche pas
        }
        let mut backup = None;
        if input.kind == BrowseKind::Mod {
            // Le même mod sous un autre nom (modpack, ajout manuel, autre lanceur) : `remove_old_versions` ne le voit pas,
            // il serait resté à côté du nouveau jar (« Duplicate mod »). Même critère que `check_content`.
            let new_jar = store_root.join(&obj.rel_path);
            let disabled = format!("{}.disabled", pl.name);
            let prov = mods::read_provenance(game_dir);
            let mut same = mod_fix::same_mod_in_instance(
                game_dir,
                inst.loader.loader,
                &new_jar,
                &[pl.name.as_str(), disabled.as_str()],
            )?;
            // Même projet (même provenance) : déjà géré, sans sauvegarde, par `remove_old_versions`.
            same.retain(|f| {
                !prov
                    .get(f.strip_suffix(".disabled").unwrap_or(f))
                    .is_some_and(|p| p.source == pl.source.as_str() && p.id == pl.project_id)
            });
            // Une dépendance désactivée (`.jar.disabled`) ne la fournit pas : on ne saute que si un jar activé la porte.
            if *is_dep && same.iter().any(|f| !f.ends_with(".disabled")) {
                continue; // dépendance déjà fournie sous un autre nom : pas de doublon
            }
            backup = mod_fix::backup_replaced(game_dir, &same)?;
            let r =
                mods::remove_old_versions(game_dir, pl.source.as_str(), &pl.project_id, std::slice::from_ref(&pl.name));
            if let Err(e) = r {
                if let Some(b) = backup.take() {
                    b.rollback(game_dir);
                }
                return Err(e);
            }
            let _ = std::fs::remove_file(mods_dir.join(format!("{}.disabled", pl.name)));
        }
        if let Err(e) = link_into(game_dir, &format!("{dir}/{}", pl.name), &store_root.join(&obj.rel_path)) {
            if let Some(b) = backup.take() {
                b.rollback(game_dir);
            }
            return Err(e);
        }
        index.add_ref(&obj.sha256)?;
        if input.kind != BrowseKind::Mod {
            // Pack de ressources / shader : l'ancienne version du même projet part, une fois la nouvelle posée
            // (un échec de liaison laisse l'ancienne en place ; pas de sauvegarde : il se retélécharge).
            mods::remove_old_versions_in(
                game_dir,
                dir,
                pl.source.as_str(),
                &pl.project_id,
                std::slice::from_ref(&pl.name),
            )?;
        }
        let recorded = mods::record_provenance(
            game_dir,
            &[(
                mods::provenance_key(dir, &pl.name),
                Provenance { source: pl.source.as_str().into(), id: pl.project_id.clone() },
            )],
        );
        // Le jar est posé : on consigne la sauvegarde même si la provenance n'a pas pu être écrite (`undo` retire le jar posé).
        if let Some(b) = backup {
            report.replaced.extend(b.files());
            b.commit(game_dir, &pl.name, &obj.sha256);
        }
        recorded?;
        report.installed.push(pl.name.clone());
    }
    Ok(report)
}

/// Télécharge le fichier d'un modpack (`.mrpack` Modrinth, zip CurseForge) et le copie sous `tmp_dir`
/// avec son nom d'origine. L'appelant lance ensuite l'import. Renvoie le chemin du fichier copié.
pub async fn fetch_modpack(
    p: &Providers,
    input: &BrowseInstallInput,
    store_root: &Path,
    index: &StoreIndex,
    tmp_dir: &Path,
    dl: &DlOptions,
    progress: ProgressCb<'_>,
) -> Result<(PathBuf, PackOrigin)> {
    if input.kind != BrowseKind::Modpack {
        return Err(invalid("ce n'est pas un modpack"));
    }
    let ext = match input.source {
        BrowseSource::Modrinth => ".mrpack",
        BrowseSource::Curseforge => ".zip",
    };
    let (pl, _) = plan_main(p, input, None, None, ext).await?;
    progress(0, 1, &pl.name);
    let obj = fetch(&pl, store_root, index, dl).await?;
    std::fs::create_dir_all(tmp_dir)?;
    let dest = tmp_dir.join(&pl.name);
    std::fs::copy(store_root.join(&obj.rel_path), &dest)?;
    progress(1, 1, &pl.name);
    // Projet et version réellement téléchargés (la plus récente compatible quand `version_id` est absent).
    let origin = PackOrigin {
        source: pl.source.as_str().to_string(),
        project_id: pl.project_id.clone(),
        version_id: pl.version_id.clone(),
    };
    Ok((dest, origin))
}

/// Durée maximale de la recherche d'un `.mrpack` local dans le catalogue.
const PACK_LOOKUP_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Retrouve le projet et la version Modrinth d'un `.mrpack` local par son SHA-1 (`/version_file/{sha1}`).
/// Meilleur effort : `None` si Modrinth ne connaît pas le fichier (pack modifié ou non publié), hors ligne ou
/// trop lent. Ne renvoie jamais d'erreur, l'import ne doit pas en dépendre.
pub async fn resolve_pack_origin(p: &Providers, file: &Path) -> Option<PackOrigin> {
    let path = file.to_path_buf();
    let sha1 = match tokio::task::spawn_blocking(move || crate::unknown_mods::sha1_file(&path)).await {
        Ok(Ok(h)) => h,
        _ => return None,
    };
    match tokio::time::timeout(PACK_LOOKUP_BUDGET, p.modrinth.version_from_hash(&sha1)).await {
        Ok(Ok(Some(v))) => Some(PackOrigin {
            source: BrowseSource::Modrinth.as_str().to_string(),
            project_id: v.project_id,
            version_id: v.id,
        }),
        Ok(Ok(None)) => None,
        Ok(Err(e)) => {
            tracing::warn!("origine du modpack : recherche par empreinte impossible : {e}");
            None
        }
        Err(_) => {
            tracing::warn!("origine du modpack : délai dépassé");
            None
        }
    }
}

#[cfg(test)]
mod tests;
