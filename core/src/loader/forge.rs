//! Tâche L4 : installation du loader Forge (deux ères).
//!
//! * Moderne (Minecraft >= 1.13) : `install_profile.json` + `version.json` + processeurs, comme NeoForge
//!   (les types et l'exécution des processeurs de `neoforge` sont réutilisés).
//! * Ancienne (<= 1.12.2) : `install_profile.json` avec `versionInfo` et jar universel à copier ; sans processeurs.
//!
//! Flux : `list_versions` / `recommended` -> `download_installer` -> `parse_installer` -> `install`
//! (libraries, version.json, processeurs via `ProcessRunner`) -> `merge_with_vanilla`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::loader::fabric::LoaderVersion;
pub use crate::loader::neoforge::{InstallerProfile, ProcessContext, ProcessReport, ProcessRunner, ProcessSpec};
use crate::mojang::versions::sha1_hex;
use crate::types::{Error, Result};

pub const DEFAULT_MAVEN_URL: &str = "https://maven.minecraftforge.net";
pub const DEFAULT_FILES_URL: &str = "https://files.minecraftforge.net";

const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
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

mod installer;

pub use installer::*;

#[cfg(test)]
mod tests;
