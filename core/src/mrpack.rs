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

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde::Deserialize;
use zip::ZipArchive;

use crate::instance::InstanceStore;
use crate::mods::{self, Provenance};
use crate::providers::curseforge::{CfResolver, MAX_FILE_BYTES};
use crate::providers::modrinth_api::{FileHashes, VersionFile};
use crate::providers::modrinth_dl::{fetch_into_store, fetch_into_store_unverified, DlOptions, StoredObject};
use crate::store::index::StoreIndex;
use crate::store::link::link_into;
use crate::types::{Error, Instance, Loader, LoaderSpec, Result};

const INDEX_NAME: &str = "modrinth.index.json";
pub(crate) const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
/// Dossiers autorisés pour les fichiers listés dans l'index.
const FILE_DIRS: &[&str] = &["mods", "config", "resourcepacks", "shaderpacks", "datapacks", "defaultconfigs", "kubejs"];
/// Extensions exécutables refusées (fichiers du pack et overrides).
const DANGEROUS_EXT: &[&str] = &["exe", "bat", "cmd", "dll", "ps1", "com", "scr", "msi", "vbs", "lnk", "sh"];
const DEFAULT_HOSTS: &[&str] = &["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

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
fn modrinth_project_from_url(urls: &[String]) -> Option<Provenance> {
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
struct RawIndex {
    format_version: u32,
    #[serde(default)]
    game: Option<String>,
    #[serde(default)]
    version_id: String,
    name: String,
    #[serde(default)]
    files: Vec<RawFile>,
    dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    path: String,
    #[serde(default)]
    hashes: RawHashes,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: u64,
    #[serde(default)]
    env: Option<MrpackEnv>,
}

#[derive(Deserialize, Default)]
struct RawHashes {
    #[serde(default)]
    sha1: String,
    #[serde(default)]
    sha512: String,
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

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

// ---------- Validation des chemins ----------

/// Nom de fichier à extension exécutable (`DANGEROUS_EXT`), quel que soit le dossier.
pub fn has_dangerous_ext(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name);
    match last.rsplit_once('.') {
        Some((_, ext)) => DANGEROUS_EXT.iter().any(|d| ext.eq_ignore_ascii_case(d)),
        None => false,
    }
}

/// Valide un chemin relatif du pack (séparateur `/` uniquement). Retourne le premier segment.
pub(crate) fn validate_rel(path: &str) -> Result<&str> {
    let bad = |why: &str| invalid(format!("chemin du pack refusé ({why}) : {path:?}"));
    if path.is_empty() {
        return Err(bad("vide"));
    }
    if path.starts_with('/') {
        return Err(bad("absolu"));
    }
    if path.contains('\\') {
        return Err(bad("antislash"));
    }
    if path.contains(':') {
        return Err(bad("lettre de lecteur ou flux"));
    }
    if path.chars().any(|c| c.is_control()) {
        return Err(bad("caractère de contrôle"));
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(bad("segment vide, '.' ou '..'"));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(bad("segment finissant par '.' ou espace"));
        }
    }
    if has_dangerous_ext(path) {
        return Err(bad("extension exécutable"));
    }
    Ok(path.split('/').next().unwrap_or(path))
}

pub(crate) fn validate_file_path(path: &str) -> Result<()> {
    let first = validate_rel(path)?;
    if !path.contains('/') || !FILE_DIRS.contains(&first) {
        return Err(invalid(format!(
            "chemin du pack hors des dossiers autorisés ({}) : {path:?}",
            FILE_DIRS.join(", ")
        )));
    }
    Ok(())
}

pub(crate) fn check_url(url: &str, opts: &ImportOptions) -> Result<()> {
    let u = url::Url::parse(url).map_err(|e| invalid(format!("URL invalide {url:?} : {e}")))?;
    match u.scheme() {
        "https" => {}
        "http" if opts.allow_http => {}
        s => return Err(invalid(format!("schéma refusé ({s}) : {url}"))),
    }
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if !opts.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        return Err(invalid(format!("hôte de téléchargement non autorisé ({host}) : {url}")));
    }
    Ok(())
}

// ---------- Index ----------

fn read_index_json(archive: &mut ZipArchive<File>) -> Result<Vec<u8>> {
    let entry = archive.by_name(INDEX_NAME).map_err(|_| invalid(format!("{INDEX_NAME} absent du pack")))?;
    if entry.size() > MAX_INDEX_BYTES {
        return Err(invalid(format!("{INDEX_NAME} trop gros")));
    }
    let mut buf = Vec::new();
    entry
        .take(MAX_INDEX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| invalid(format!("{INDEX_NAME} illisible : {e}")))?;
    if buf.len() as u64 > MAX_INDEX_BYTES {
        return Err(invalid(format!("{INDEX_NAME} trop gros")));
    }
    Ok(buf)
}

pub(crate) fn open_zip(zip_path: &Path) -> Result<ZipArchive<File>> {
    let f = File::open(zip_path)?;
    let a = ZipArchive::new(f).map_err(|e| invalid(format!("archive de modpack invalide : {e}")))?;
    if a.len() > MAX_ENTRIES {
        return Err(invalid("trop d'entrées dans l'archive"));
    }
    Ok(a)
}

fn loader_from(deps: &BTreeMap<String, String>) -> Result<LoaderSpec> {
    let mut found = Vec::new();
    for (key, loader) in [
        ("fabric-loader", Loader::Fabric),
        ("quilt-loader", Loader::Quilt),
        ("neoforge", Loader::NeoForge),
        ("forge", Loader::Forge),
    ] {
        if let Some(v) = deps.get(key) {
            found.push(LoaderSpec { loader, version: v.trim().to_string() });
        }
    }
    match found.len() {
        0 => Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        1 => {
            let l = found.remove(0);
            if l.version.is_empty() {
                return Err(invalid("version du loader vide"));
            }
            Ok(l)
        }
        _ => Err(invalid("plusieurs loaders déclarés dans dependencies")),
    }
}

fn parse_index_bytes(bytes: &[u8]) -> Result<MrpackIndex> {
    let raw: RawIndex = serde_json::from_slice(bytes).map_err(|e| invalid(format!("{INDEX_NAME} invalide : {e}")))?;
    if raw.format_version != 1 {
        return Err(invalid(format!("formatVersion non supporté : {}", raw.format_version)));
    }
    if raw.game.as_deref().is_some_and(|g| g != "minecraft") {
        return Err(invalid("jeu non supporté (minecraft attendu)"));
    }
    let minecraft = raw.dependencies.get("minecraft").map(|s| s.trim().to_string()).unwrap_or_default();
    if minecraft.is_empty() {
        return Err(invalid("dépendance minecraft absente"));
    }
    let loader = loader_from(&raw.dependencies)?;
    let mut files = Vec::with_capacity(raw.files.len());
    let mut seen = HashSet::new();
    for f in raw.files {
        validate_file_path(&f.path)?;
        if !seen.insert(f.path.to_ascii_lowercase()) {
            return Err(invalid(format!("chemin dupliqué dans le pack : {:?}", f.path)));
        }
        if f.downloads.is_empty() {
            return Err(invalid(format!("{} : aucune URL de téléchargement", f.path)));
        }
        if f.hashes.sha1.is_empty() && f.hashes.sha512.is_empty() {
            return Err(invalid(format!("{} : aucun hash", f.path)));
        }
        let provenance = modrinth_project_from_url(&f.downloads);
        files.push(MrpackFile {
            path: f.path,
            sha1: f.hashes.sha1,
            sha512: f.hashes.sha512,
            downloads: f.downloads,
            file_size: f.file_size,
            env: f.env,
            unverified: false,
            tolerant: false,
            provenance,
        });
    }
    Ok(MrpackIndex { name: raw.name, version_id: raw.version_id, minecraft, loader, files })
}

/// Lit et valide `modrinth.index.json`.
pub fn parse_index(zip_path: &Path) -> Result<MrpackIndex> {
    let mut archive = open_zip(zip_path)?;
    let bytes = read_index_json(&mut archive)?;
    parse_index_bytes(&bytes)
}

// ---------- Overrides ----------

/// Préfixes des dossiers du zip copiés tels quels dans l'instance.
pub(crate) struct Layout {
    pub(crate) common: String,
    pub(crate) client: Option<String>,
}

impl Layout {
    pub(crate) fn mrpack() -> Self {
        Self { common: "overrides/".into(), client: Some("client-overrides/".into()) }
    }
}

pub(crate) struct OverrideEntry {
    pub(crate) index: usize,
    pub(crate) rel: String,
}

/// Valide toutes les entrées d'overrides (zip-slip, extensions, bombe) sans rien écrire.
/// Retourne les entrées dans l'ordre d'application (`overrides/` puis `client-overrides/`).
pub(crate) fn plan_overrides(
    archive: &mut ZipArchive<File>,
    opts: &ImportOptions,
    layout: &Layout,
) -> Result<Vec<OverrideEntry>> {
    let mut common = Vec::new();
    let mut client = Vec::new();
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let e = archive.by_index_raw(i).map_err(|e| invalid(format!("entrée {i} illisible : {e}")))?;
        let name = e.name().map_err(|e| invalid(format!("entrée {i} : nom illisible : {e}")))?.into_owned();
        let (prefix, is_client) = if let Some(r) = layout.client.as_deref().and_then(|c| name.strip_prefix(c)) {
            (r, true)
        } else if let Some(r) = name.strip_prefix(layout.common.as_str()) {
            (r, false)
        } else {
            continue;
        };
        if prefix.is_empty() {
            continue; // dossier racine
        }
        if let Some(mode) = e.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(invalid(format!("lien symbolique refusé dans l'archive : {name:?}")));
            }
        }
        let is_dir = name.ends_with('/');
        let rel = prefix.trim_end_matches('/');
        if is_dir {
            if !rel.is_empty() {
                validate_rel(rel)?;
            }
            continue;
        }
        validate_rel(rel)?;
        let size = e.size();
        let comp = e.compressed_size();
        if size >= 1024 * 1024 && comp > 0 && size / comp > opts.max_ratio {
            return Err(invalid(format!("ratio de compression suspect (zip bomb) : {name:?}")));
        }
        total = total.saturating_add(size);
        if total > opts.max_total_bytes {
            return Err(invalid("taille décompressée totale trop grande (zip bomb)"));
        }
        let entry = OverrideEntry { index: i, rel: rel.to_string() };
        if is_client {
            client.push(entry);
        } else {
            common.push(entry);
        }
    }
    common.extend(client);
    Ok(common)
}

pub(crate) fn extract_overrides(
    archive: &mut ZipArchive<File>,
    plan: &[OverrideEntry],
    game_dir: &Path,
    opts: &ImportOptions,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut budget = opts.max_total_bytes;
    for item in plan {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let entry = archive.by_index(item.index).map_err(|e| invalid(format!("{} : {e}", item.rel)))?;
        let declared = entry.size();
        let mut dest = game_dir.to_path_buf();
        for seg in item.rel.split('/') {
            dest.push(seg);
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Un fichier déjà installé peut être un hardlink vers le magasin : ne jamais écrire à travers.
        if std::fs::symlink_metadata(&dest).is_ok() {
            std::fs::remove_file(&dest)?;
        }
        let mut out = File::create(&dest)?;
        let limit = declared.min(budget);
        let mut reader = entry.take(limit + 1);
        let written = std::io::copy(&mut reader, &mut out)?;
        out.flush()?;
        if written > declared || written > budget {
            drop(out);
            let _ = std::fs::remove_file(&dest);
            return Err(invalid(format!("{} : taille réelle supérieure à celle déclarée (zip bomb)", item.rel)));
        }
        budget -= written;
    }
    Ok(())
}

// ---------- Import ----------

pub(crate) fn sanitize_name(name: &str) -> String {
    let cleaned: String =
        name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    let cleaned: String = cleaned.trim().chars().take(64).collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "Modpack".to_string()
    } else {
        cleaned
    }
}

fn with_file_ctx(path: &str, e: Error) -> Error {
    match e {
        Error::Integrity { expected, actual } => Error::Integrity { expected: format!("{path} : {expected}"), actual },
        Error::Network(m) => Error::Network(format!("{path} : {m}")),
        Error::Invalid(m) => Error::Invalid(format!("{path} : {m}")),
        Error::NotFound(m) => Error::NotFound(format!("{path} : {m}")),
        Error::Io(e) => Error::Other(format!("{path} : {e}")),
        Error::Other(m) => Error::Other(format!("{path} : {m}")),
        other => other,
    }
}

pub(crate) async fn fetch_file(
    file: &MrpackFile,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
) -> Result<StoredObject> {
    if file.unverified {
        let Some(url) = file.downloads.first() else {
            return Err(with_file_ctx(&file.path, Error::Network("aucune URL".into())));
        };
        return fetch_into_store_unverified(url, MAX_FILE_BYTES, store_root, index, dl)
            .await
            .map_err(|e| with_file_ctx(&file.path, e));
    }
    let filename = file.path.rsplit('/').next().unwrap_or(&file.path).to_string();
    let mut last = Error::Network("aucune URL".into());
    for url in &file.downloads {
        let vf = VersionFile {
            url: url.clone(),
            filename: filename.clone(),
            primary: true,
            size: file.file_size,
            hashes: FileHashes { sha1: file.sha1.clone(), sha512: file.sha512.clone() },
        };
        match fetch_into_store(&vf, store_root, index, dl).await {
            Ok(o) => return Ok(o),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => last = e,
        }
    }
    Err(with_file_ctx(&file.path, last))
}

/// Importe un `.mrpack` : crée l'instance, télécharge et installe les fichiers, extrait les overrides.
#[allow(clippy::too_many_arguments)]
pub async fn import(
    zip_path: &Path,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<Instance> {
    let mut archive = open_zip(zip_path)?;
    let bytes = read_index_json(&mut archive)?;
    let pack = parse_index_bytes(&bytes)?;
    for f in &pack.files {
        for u in &f.downloads {
            check_url(u, opts)?;
        }
    }
    import_pack(pack, archive, &Layout::mrpack(), instances, store_root, index, opts, progress, cancel)
        .await
        .map(|(i, _)| i)
}

/// Crée l'instance décrite par `pack`, installe ses fichiers puis extrait les overrides de `layout`.
#[allow(clippy::too_many_arguments)]
async fn import_pack(
    pack: MrpackIndex,
    mut archive: ZipArchive<File>,
    layout: &Layout,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<(Instance, Vec<String>)> {
    let plan = plan_overrides(&mut archive, opts, layout)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }

    let name = sanitize_name(&pack.name);
    let instance = match instances.create(&name, &pack.minecraft, pack.loader.clone(), opts.ram_mb) {
        Err(Error::Invalid(_)) => instances.create("Modpack", &pack.minecraft, pack.loader.clone(), opts.ram_mb)?,
        other => other?,
    };
    let mut installed: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let res = run_import(
        &instance,
        &pack,
        &mut archive,
        &plan,
        instances,
        store_root,
        index,
        opts,
        &progress,
        &cancel,
        &mut installed,
        &mut missing,
    )
    .await;
    match res {
        Ok(()) => instances.get(&instance.id).map(|i| (i, missing)),
        Err(e) => {
            for sha in &installed {
                let _ = index.release_ref(sha);
            }
            let _ = instances.delete(&instance.id);
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_import(
    instance: &Instance,
    pack: &MrpackIndex,
    archive: &mut ZipArchive<File>,
    plan: &[OverrideEntry],
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: &Option<FilesProgress>,
    cancel: &Arc<AtomicBool>,
    installed: &mut Vec<String>,
    missing: &mut Vec<String>,
) -> Result<()> {
    let game_dir = instances.game_dir(&instance.id)?;
    let dl = DlOptions { cancel: cancel.clone(), progress: None, ..opts.dl.clone() };
    // Un fichier sans hash déjà fourni par les overrides au même chemin n'est pas retéléchargé.
    let in_overrides: HashSet<String> = plan.iter().map(|o| o.rel.to_ascii_lowercase()).collect();
    let files: Vec<&MrpackFile> = pack
        .files
        .iter()
        .filter(|f| !f.client_unsupported() && !(f.tolerant && in_overrides.contains(&f.path.to_ascii_lowercase())))
        .collect();
    let total = files.len() as u32;
    let mut done = 0u32;
    // Provenance des jars posés, écrite en une fois après la boucle (l'ordre d'arrivée est aléatoire).
    let mut provenance: Vec<(String, Provenance)> = Vec::new();
    // Fichiers d'index effectivement posés (pas les manquants), avec leur objet du magasin : relevé de l'installation.
    let mut placed: Vec<(&MrpackFile, String)> = Vec::new();
    // Fichiers tolérants non récupérés : le relevé garde leur empreinte attendue (le joueur les posera).
    let mut expected_missing: Vec<&MrpackFile> = Vec::new();
    let mut results = stream::iter(files.iter().copied())
        .map(|f| {
            let dl = &dl;
            async move { (f, fetch_file(f, store_root, index, dl).await) }
        })
        .buffer_unordered(opts.concurrency.max(1));
    while let Some((f, res)) = results.next().await {
        let obj = match res {
            Ok(o) => o,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) if f.tolerant => {
                expected_missing.push(f);
                tracing::warn!("mod CurseForge non récupéré ({}) : {e}", f.path);
                missing.push(f.path.rsplit('/').next().unwrap_or(&f.path).to_string());
                done += 1;
                if let Some(p) = progress {
                    p(done, total);
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        let src = store_root.join(&obj.rel_path);
        link_into(&game_dir, &f.path, &src).map_err(|e| with_file_ctx(&f.path, e))?;
        index.add_ref(&obj.sha256)?;
        placed.push((f, obj.sha256.clone()));
        installed.push(obj.sha256);
        if let (Some(name), Some(p)) = (mod_jar_name(&f.path), &f.provenance) {
            provenance.push((name.to_string(), p.clone()));
        }
        done += 1;
        if let Some(p) = progress {
            p(done, total);
        }
    }
    drop(results);
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    extract_overrides(archive, plan, &game_dir, opts, cancel)?;
    // Un override qui remplace un jar du pack en change le contenu : on n'en garde pas la provenance.
    provenance.retain(|(name, _)| !in_overrides.contains(&format!("mods/{name}").to_ascii_lowercase()));
    // Sans cette provenance, les dépendances du catalogue, les mises à jour et `remove_old_versions` ignorent ces mods.
    mods::record_provenance(&game_dir, &provenance)?;
    // Sans relevé, une mise à jour retélécharge l'ancien pack : ce n'est donc pas fatal pour l'import.
    let placed: Vec<crate::modpack_update::PlacedFile<'_>> =
        placed.iter().map(|(file, sha256)| crate::modpack_update::PlacedFile { file, sha256 }).collect();
    if let Err(e) = crate::modpack_update::write_install_record(&game_dir, &placed, &expected_missing, archive, plan) {
        tracing::warn!("relevé du modpack non écrit : {e}");
    }
    Ok(())
}

// ---------- CurseForge et zip générique ----------

/// Format d'une archive de modpack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackKind {
    Modrinth,
    CurseForge,
    Plain,
}

/// Cible choisie par l'utilisateur pour un zip sans métadonnées (dossier d'instance brut).
#[derive(Debug, Clone)]
pub struct PlainSpec {
    pub name: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
}

/// Détecte le format de l'archive.
pub fn detect(zip_path: &Path) -> Result<PackKind> {
    let mut archive = open_zip(zip_path)?;
    if archive.by_name(INDEX_NAME).is_ok() {
        return Ok(PackKind::Modrinth);
    }
    if crate::cf_pack::read_cf_manifest(&mut archive).is_some() {
        return Ok(PackKind::CurseForge);
    }
    Ok(PackKind::Plain)
}

/// Résultat d'un import CurseForge : l'instance et les mods qu'on n'a pas pu récupérer.
#[derive(Debug, Clone)]
pub struct CfImportResult {
    pub instance: Instance,
    /// Descriptions lisibles des mods manquants (nom de fichier, ou `projet X / fichier Y`).
    pub missing: Vec<String>,
}

/// Importe un zip CurseForge SANS clé API. Les `.jar` déjà dans les overrides ne sont pas
/// retéléchargés ; les autres sont résolus via l'endpoint web (redirection vers le CDN) puis
/// téléchargés sans hash de référence. Un mod introuvable n'échoue pas l'import : il est listé
/// dans `missing`.
#[allow(clippy::too_many_arguments)]
pub async fn import_curseforge(
    zip_path: &Path,
    cf: &CfResolver,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<CfImportResult> {
    let mut archive = open_zip(zip_path)?;
    let pack = crate::cf_pack::read(&mut archive, cf, opts, &cancel).await?;
    let mut missing = pack.missing;
    let (instance, dl_missing) =
        import_pack(pack.index, archive, &pack.layout, instances, store_root, index, &pack.opts, progress, cancel)
            .await?;
    missing.extend(dl_missing);
    Ok(CfImportResult { instance, missing })
}

/// Dossier racine du contenu d'un zip générique, avec `/` final (vide si le contenu est à la racine).
/// Retire un unique dossier englobant (sauf `mods/`, `config/`...) puis `.minecraft/` ou `minecraft/`.
fn plain_root(archive: &mut ZipArchive<File>) -> String {
    let mut names = Vec::new();
    for i in 0..archive.len() {
        if let Ok(n) = archive.by_index_raw(i).and_then(|e| e.name().map(|n| n.into_owned())) {
            if !n.is_empty() && !n.starts_with("__MACOSX/") {
                names.push(n);
            }
        }
    }
    let mut first: Option<&str> = None;
    let mut single = true;
    for n in &names {
        match n.split_once('/') {
            None => {
                single = false;
                break;
            }
            Some((seg, _)) => match first {
                None => first = Some(seg),
                Some(f) if f == seg => {}
                Some(_) => {
                    single = false;
                    break;
                }
            },
        }
    }
    let mut root = String::new();
    if let (true, Some(f)) = (single, first) {
        if !FILE_DIRS.contains(&f) {
            root = format!("{f}/");
        }
    }
    for sub in [".minecraft/", "minecraft/"] {
        let candidate = format!("{root}{sub}");
        if names.iter().any(|n| n.starts_with(&candidate)) {
            root = candidate;
            break;
        }
    }
    root
}

/// Importe un zip sans métadonnées : son contenu est extrait tel quel dans l'instance.
pub async fn import_plain(
    zip_path: &Path,
    spec: &PlainSpec,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    cancel: Arc<AtomicBool>,
) -> Result<Instance> {
    let mut archive = open_zip(zip_path)?;
    let root = plain_root(&mut archive);
    let pack = MrpackIndex {
        name: spec.name.clone(),
        version_id: String::new(),
        minecraft: spec.minecraft.clone(),
        loader: spec.loader.clone(),
        files: Vec::new(),
    };
    let layout = Layout { common: root, client: None };
    import_pack(pack, archive, &layout, instances, store_root, index, opts, None, cancel).await.map(|(i, _)| i)
}

#[cfg(test)]
mod tests;
