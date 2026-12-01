//! Tâche L4 : installation du loader Forge (deux ères).
//!
//! * Moderne (Minecraft >= 1.13) : `install_profile.json` + `version.json` + processeurs, comme NeoForge
//!   (les types et l'exécution des processeurs de `neoforge` sont réutilisés).
//! * Ancienne (<= 1.12.2) : `install_profile.json` avec `versionInfo` et jar universel à copier ; sans processeurs.
//!
//! Flux : `list_versions` / `recommended` -> `download_installer` -> `parse_installer` -> `install`
//! (libraries, version.json, processeurs via `ProcessRunner`) -> `merge_with_vanilla`.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::loader::fabric::{InstalledProfile, LoaderVersion, MergedVersion};
use crate::loader::neoforge::{self, NeoForgeClient};
pub use crate::loader::neoforge::{InstallerProfile, ProcessContext, ProcessReport, ProcessRunner, ProcessSpec};
use crate::mojang::libraries::maven_path;
use crate::mojang::versions::{sha1_hex, VersionJson};
use crate::types::{Error, Result};

pub const DEFAULT_MAVEN_URL: &str = "https://maven.minecraftforge.net";
pub const DEFAULT_FILES_URL: &str = "https://files.minecraftforge.net";

const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_INSTALLER_BYTES: usize = 512 * 1024 * 1024;
const MAX_LIST_BYTES: usize = 32 * 1024 * 1024;

/// Ère de l'installeur Forge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Era {
    /// <= 1.12.2 : `versionInfo` + jar universel, pas de processeurs.
    Legacy,
    /// >= 1.13 : `version.json` + processeurs.
    Modern,
}

/// Ère attendue pour une version Minecraft (une version illisible est considérée comme moderne).
pub fn era_for(minecraft: &str) -> Era {
    let minor = minecraft.split('.').nth(1).and_then(|m| m.parse::<u32>().ok());
    match minor {
        Some(m) if m <= 12 => Era::Legacy,
        _ => Era::Modern,
    }
}

fn check_token(what: &str, s: &str) -> Result<()> {
    let ok = !s.is_empty()
        && s != ".."
        && !s.contains("..")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("{what} invalide « {s} »")))
    }
}

fn check_rel(rel: &str) -> Result<()> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.split('/').any(|s| s == "..") {
        return Err(Error::Invalid(format!("chemin invalide « {rel} »")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------------------------

/// Promotions Forge (`promotions_slim.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Promotions {
    promos: std::collections::BTreeMap<String, String>,
}

impl Promotions {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Raw {
            promos: std::collections::BTreeMap<String, String>,
        }
        let raw: Raw =
            serde_json::from_slice(bytes).map_err(|e| Error::Network(format!("promotions Forge invalides : {e}")))?;
        Ok(Self { promos: raw.promos })
    }

    pub fn recommended(&self, minecraft: &str) -> Option<&str> {
        self.promos.get(&format!("{minecraft}-recommended")).map(String::as_str)
    }

    pub fn latest(&self, minecraft: &str) -> Option<&str> {
        self.promos.get(&format!("{minecraft}-latest")).map(String::as_str)
    }
}

/// Extrait les `<version>` du `maven-metadata.xml` (balayage simple, sans dépendance XML).
pub fn parse_maven_metadata(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(s) = rest.find("<version>") {
        let after = &rest[s + "<version>".len()..];
        let Some(e) = after.find("</version>") else { break };
        out.push(after[..e].trim().to_string());
        rest = &after[e + "</version>".len()..];
    }
    out
}

fn sort_key(v: &str) -> Vec<u64> {
    v.split('-').next().unwrap_or("").split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
}

/// Filtre `<mc>-<version>` et trie, de la plus récente à la plus ancienne. `version` = partie après `<mc>-`
/// (ex. `47.2.0` ou `10.13.4.1614-1.7.10`). `stable` = aucune lettre dans la version.
pub fn filter_versions(all: &[String], minecraft: &str) -> Result<Vec<LoaderVersion>> {
    check_token("version Minecraft", minecraft)?;
    let prefix = format!("{minecraft}-");
    let mut out: Vec<LoaderVersion> = all
        .iter()
        .filter_map(|v| v.strip_prefix(&prefix))
        .filter(|v| !v.is_empty())
        .map(|v| LoaderVersion { version: v.to_string(), stable: !v.bytes().any(|b| b.is_ascii_alphabetic()) })
        .collect();
    out.sort_by(|a, b| sort_key(&b.version).cmp(&sort_key(&a.version)).then_with(|| b.version.cmp(&a.version)));
    out.dedup_by(|a, b| a.version == b.version);
    Ok(out)
}

pub struct ForgeClient {
    http: reqwest::Client,
    maven_url: String,
    files_url: String,
}

impl Default for ForgeClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ForgeClient {
    pub fn new() -> Self {
        Self::with_urls(DEFAULT_MAVEN_URL, DEFAULT_FILES_URL)
    }

    /// `maven_url` : base du Maven Forge ; `files_url` : base de `files.minecraftforge.net` (promotions).
    pub fn with_urls(maven_url: impl Into<String>, files_url: impl Into<String>) -> Self {
        Self {
            http: crate::http::client(),
            maven_url: maven_url.into().trim_end_matches('/').to_string(),
            files_url: files_url.into().trim_end_matches('/').to_string(),
        }
    }

    async fn get_bytes(&self, url: &str, limit: usize) -> Result<Vec<u8>> {
        let resp = self.http.get(url).send().await.map_err(crate::http::net_error)?;
        let status = resp.status();
        if status.as_u16() == 404 {
            return Err(Error::NotFound(url.to_string()));
        }
        if !status.is_success() {
            return Err(Error::Network(format!("HTTP {} pour {url}", status.as_u16())));
        }
        if resp.content_length().is_some_and(|l| l > limit as u64) {
            return Err(Error::Invalid(format!("réponse trop volumineuse pour {url}")));
        }
        let bytes = resp.bytes().await.map_err(crate::http::net_error)?;
        if bytes.len() > limit {
            return Err(Error::Invalid(format!("réponse trop volumineuse pour {url}")));
        }
        Ok(bytes.to_vec())
    }

    /// Versions Forge pour `minecraft`, de la plus récente à la plus ancienne.
    pub async fn list_versions(&self, minecraft: &str) -> Result<Vec<LoaderVersion>> {
        check_token("version Minecraft", minecraft)?;
        let url = format!("{}/net/minecraftforge/forge/maven-metadata.xml", self.maven_url);
        let bytes = self.get_bytes(&url, MAX_LIST_BYTES).await?;
        filter_versions(&parse_maven_metadata(&String::from_utf8_lossy(&bytes)), minecraft)
    }

    async fn promotions(&self) -> Result<Promotions> {
        let url = format!("{}/net/minecraftforge/forge/promotions_slim.json", self.files_url);
        Promotions::parse(&self.get_bytes(&url, MAX_JSON_BYTES as usize).await?)
    }

    /// Version recommandée pour `minecraft` (`NotFound` s'il n'y en a pas).
    pub async fn recommended(&self, minecraft: &str) -> Result<String> {
        check_token("version Minecraft", minecraft)?;
        self.promotions()
            .await?
            .recommended(minecraft)
            .map(str::to_string)
            .ok_or_else(|| Error::NotFound(format!("Forge recommandé pour Minecraft {minecraft}")))
    }

    /// Dernière version (`latest`) pour `minecraft`.
    pub async fn latest(&self, minecraft: &str) -> Result<String> {
        check_token("version Minecraft", minecraft)?;
        self.promotions()
            .await?
            .latest(minecraft)
            .map(str::to_string)
            .ok_or_else(|| Error::NotFound(format!("Forge latest pour Minecraft {minecraft}")))
    }

    /// Télécharge l'installeur de `<minecraft>-<version>` dans `dest` (atomique) après vérification du `.sha1`.
    /// Les anciennes versions sont aussi publiées sous `<mc>-<version>-<mc>` : essayé en second.
    pub async fn download_installer(&self, minecraft: &str, version: &str, dest: &Path) -> Result<()> {
        check_token("version Minecraft", minecraft)?;
        check_token("version Forge", version)?;
        let ids = [format!("{minecraft}-{version}"), format!("{minecraft}-{version}-{minecraft}")];
        let mut found = None;
        for id in &ids {
            let url = format!("{}/net/minecraftforge/forge/{id}/forge-{id}-installer.jar", self.maven_url);
            match self.get_bytes(&url, MAX_INSTALLER_BYTES).await {
                Ok(b) => {
                    found = Some((url, b));
                    break;
                }
                Err(Error::NotFound(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        let (url, bytes) = found.ok_or_else(|| Error::NotFound(format!("installeur Forge {minecraft}-{version}")))?;
        let sha_text = self.get_bytes(&format!("{url}.sha1"), 4096).await?;
        let expected = String::from_utf8_lossy(&sha_text).split_whitespace().next().unwrap_or("").to_lowercase();
        let actual = sha1_hex(&bytes);
        if expected.is_empty() || actual != expected {
            return Err(Error::Integrity { expected, actual });
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        write_atomic(dest, &bytes)
    }
}

fn write_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    if let Err(e) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Versions Forge (client par défaut).
pub async fn list_versions(minecraft: &str) -> Result<Vec<LoaderVersion>> {
    ForgeClient::new().list_versions(minecraft).await
}

/// Version recommandée (client par défaut).
pub async fn recommended(minecraft: &str) -> Result<String> {
    ForgeClient::new().recommended(minecraft).await
}

/// Téléchargement de l'installeur (client par défaut).
pub async fn download_installer(minecraft: &str, version: &str, dest: &Path) -> Result<()> {
    ForgeClient::new().download_installer(minecraft, version, dest).await
}

// ---------------------------------------------------------------------------------------------
// Installeur
// ---------------------------------------------------------------------------------------------

/// Jar universel d'un installeur ancienne ère.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Universal {
    /// Coordonnées Maven de destination (`install.path`).
    pub coords: String,
    /// Entrée du zip (`install.filePath`).
    pub entry: String,
}

#[derive(Debug, Clone)]
pub struct ForgeInstaller {
    pub era: Era,
    /// Profil commun aux deux ères (ancienne : pas de processeurs, `version_json` = `versionInfo`).
    pub profile: InstallerProfile,
    /// Présent pour l'ancienne ère.
    pub universal: Option<Universal>,
}

fn open_checked(path: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    let file = std::fs::File::open(path)?;
    let mut ar = zip::ZipArchive::new(file).map_err(|e| Error::Invalid(format!("installeur illisible : {e}")))?;
    if ar.len() > MAX_ENTRIES {
        return Err(Error::Invalid("installeur : trop d'entrées".into()));
    }
    for i in 0..ar.len() {
        let entry = ar.by_index(i).map_err(|e| Error::Invalid(format!("installeur corrompu : {e}")))?;
        if entry.enclosed_name().is_none() {
            return Err(Error::Invalid(format!(
                "installeur : entrée dangereuse « {} »",
                String::from_utf8_lossy(entry.name_raw())
            )));
        }
    }
    Ok(ar)
}

fn read_entry(ar: &mut zip::ZipArchive<std::fs::File>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let name = name.trim_start_matches('/');
    check_rel(name)?;
    let entry = ar.by_name(name).map_err(|_| Error::NotFound(format!("{name} dans l'installeur")))?;
    if entry.size() > limit {
        return Err(Error::Invalid(format!("installeur : « {name} » trop volumineux")));
    }
    let mut buf = Vec::new();
    entry.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(Error::Invalid(format!("installeur : « {name} » trop volumineux")));
    }
    Ok(buf)
}

/// Lit le jar installeur (zip sûr, tailles bornées) et détecte l'ère d'après son contenu.
pub fn parse_installer(jar: &Path) -> Result<ForgeInstaller> {
    let mut ar = open_checked(jar)?;
    let raw: Value = serde_json::from_slice(&read_entry(&mut ar, "install_profile.json", MAX_JSON_BYTES)?)
        .map_err(|e| Error::Invalid(format!("install_profile.json invalide : {e}")))?;
    drop(ar);
    let Some(info) = raw.get("versionInfo") else {
        let profile = neoforge::parse_installer(jar)?;
        return Ok(ForgeInstaller { era: Era::Modern, profile, universal: None });
    };

    let id = info.get("id").and_then(Value::as_str).unwrap_or("");
    check_token("identifiant de version", id)?;
    let install = raw.get("install").ok_or_else(|| Error::Invalid("install_profile.json sans « install »".into()))?;
    let field = |k: &str| install.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let coords = field("path").ok_or_else(|| Error::Invalid("install.path manquant".into()))?;
    let entry = field("filePath").ok_or_else(|| Error::Invalid("install.filePath manquant".into()))?;
    check_rel(entry)?;
    maven_path(coords)?;
    let minecraft =
        field("minecraft").or_else(|| info.get("inheritsFrom").and_then(Value::as_str)).unwrap_or("").to_string();
    let libraries = info.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();
    let profile = InstallerProfile {
        installer_path: jar.to_path_buf(),
        id: id.to_string(),
        minecraft,
        data: Default::default(),
        processors: Vec::new(),
        libraries,
        version_json: info.clone(),
    };
    Ok(ForgeInstaller {
        era: Era::Legacy,
        profile,
        universal: Some(Universal { coords: coords.to_string(), entry: entry.to_string() }),
    })
}

/// Copie le jar universel de l'installeur vers `libs_dir` (ancienne ère ; no-op sinon).
pub fn extract_universal(inst: &ForgeInstaller, libs_dir: &Path) -> Result<()> {
    let Some(u) = &inst.universal else { return Ok(()) };
    let rel = maven_path(&u.coords)?;
    check_rel(&rel)?;
    let bytes = read_entry(&mut open_checked(&inst.profile.installer_path)?, &u.entry, MAX_ENTRY_BYTES)?;
    if bytes.is_empty() {
        return Err(Error::Invalid(format!("jar universel vide « {} »", u.entry)));
    }
    let dest = libs_dir.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_atomic(&dest, &bytes)
}

/// Fusion du profil Forge avec le JSON vanilla (`minecraftArguments` du profil prioritaire pour l'ancienne ère).
pub fn merge_with_vanilla(vanilla: &VersionJson, inst: &ForgeInstaller) -> MergedVersion {
    let mut merged = neoforge::merge_with_vanilla(vanilla, &inst.profile);
    if let Some(args) = inst.profile.version_json.get("minecraftArguments").and_then(Value::as_str) {
        merged.minecraft_arguments = Some(args.to_string());
    }
    merged
}

/// Installation complète : libraries (ou jar universel), `version.json` atomique, puis processeurs.
pub async fn install(
    inst: &ForgeInstaller,
    ctx: &ProcessContext,
    versions_dir: &Path,
    runner: &dyn ProcessRunner,
) -> Result<InstalledProfile> {
    match inst.era {
        Era::Legacy => extract_universal(inst, &ctx.libs_dir)?,
        Era::Modern => NeoForgeClient::new().install_libraries(&inst.profile, &ctx.libs_dir).await?,
    }
    let installed = neoforge::write_version_json(&inst.profile, versions_dir).await?;
    neoforge::run_processors(&inst.profile, ctx, runner)?;
    Ok(installed)
}

#[cfg(test)]
mod tests;
