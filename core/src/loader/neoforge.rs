//! Tâche L1 : installation du loader NeoForge.
//!
//! Flux : `list_versions` -> `download_installer` -> `parse_installer` -> `install_libraries` ->
//! `run_processors` (Java injectable) -> `write_version_json` -> `merge_with_vanilla`.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use super::installer_zip::check_rel;
use crate::loader::fabric::LoaderVersion;
use crate::mojang::libraries::maven_path;
use crate::mojang::versions::sha1_hex;
use crate::types::{Error, Result};

pub const DEFAULT_MAVEN_URL: &str = "https://maven.neoforged.net";

/// Taille maximale d'une entrée lue ou extraite de l'installeur.
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Taille maximale des JSON de l'installeur.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;

// ---------------------------------------------------------------------------------------------
// Versions et téléchargement
// ---------------------------------------------------------------------------------------------

/// Préfixe NeoForge d'une version Minecraft : `1.21.1` -> `21.1.`, `1.21` -> `21.0.`.
pub fn version_prefix(minecraft: &str) -> Result<String> {
    let parts: Vec<&str> = minecraft.split('.').collect();
    let ok = (2..=3).contains(&parts.len())
        && parts[0] == "1"
        && parts[1..].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return Err(Error::Invalid(format!("version Minecraft non prise en charge par NeoForge « {minecraft} »")));
    }
    let minor = parts.get(2).copied().unwrap_or("0");
    Ok(format!("{}.{}.", parts[1], minor))
}

fn sort_key(v: &str) -> Vec<u64> {
    v.split('-').next().unwrap_or("").split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
}

/// Filtre (par préfixe) et trie, de la plus récente à la plus ancienne. Stable = sans suffixe (`-beta`…).
pub fn filter_versions(all: &[String], minecraft: &str) -> Result<Vec<LoaderVersion>> {
    let prefix = version_prefix(minecraft)?;
    let mut out: Vec<LoaderVersion> = all
        .iter()
        .filter(|v| v.starts_with(&prefix))
        .map(|v| LoaderVersion { version: v.clone(), stable: !v.contains('-') })
        .collect();
    out.sort_by(|a, b| sort_key(&b.version).cmp(&sort_key(&a.version)).then(b.stable.cmp(&a.stable)));
    Ok(out)
}

fn check_version_chars(version: &str) -> Result<()> {
    if version.is_empty()
        || !version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
    {
        return Err(Error::Invalid(format!("version NeoForge invalide « {version} »")));
    }
    Ok(())
}

pub struct NeoForgeClient {
    http: reqwest::Client,
    maven_url: String,
}

impl Default for NeoForgeClient {
    fn default() -> Self {
        Self::new()
    }
}

impl NeoForgeClient {
    pub fn new() -> Self {
        Self::with_maven_url(DEFAULT_MAVEN_URL)
    }

    /// `url` : base du Maven (ex. `https://maven.neoforged.net`).
    pub fn with_maven_url(url: impl Into<String>) -> Self {
        Self { http: crate::http::client(), maven_url: url.into().trim_end_matches('/').to_string() }
    }

    async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        crate::mojang::versions::get_bytes(&self.http, url).await
    }

    /// Versions NeoForge pour `minecraft`, de la plus récente à la plus ancienne (bêtas incluses, `stable` = false).
    pub async fn list_versions(&self, minecraft: &str) -> Result<Vec<LoaderVersion>> {
        #[derive(Deserialize)]
        struct Listing {
            versions: Vec<String>,
        }
        let url = format!("{}/api/maven/versions/releases/net/neoforged/neoforge", self.maven_url);
        let bytes = self.get_bytes(&url).await?;
        let listing: Listing =
            serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("liste NeoForge invalide : {e}")))?;
        filter_versions(&listing.versions, minecraft)
    }

    /// Version stable la plus récente pour `minecraft`.
    pub async fn latest_stable(&self, minecraft: &str) -> Result<String> {
        self.list_versions(minecraft)
            .await?
            .into_iter()
            .find(|v| v.stable)
            .map(|v| v.version)
            .ok_or_else(|| Error::NotFound(format!("NeoForge stable pour Minecraft {minecraft}")))
    }

    /// Télécharge l'installeur dans `dest` (atomique) après vérification du `.sha1` publié par Maven.
    pub async fn download_installer(&self, version: &str, dest: &Path) -> Result<()> {
        check_version_chars(version)?;
        let url =
            format!("{}/releases/net/neoforged/neoforge/{version}/neoforge-{version}-installer.jar", self.maven_url);
        let bytes = self.get_bytes(&url).await?;
        let sha_text = self.get_bytes(&format!("{url}.sha1")).await?;
        let expected = String::from_utf8_lossy(&sha_text).split_whitespace().next().unwrap_or("").to_lowercase();
        let actual = sha1_hex(&bytes);
        if expected.is_empty() || actual != expected {
            return Err(Error::Integrity { expected, actual });
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        super::write_atomic(dest, &bytes).await
    }

    /// Télécharge (ou extrait de l'installeur) les libraries de l'installeur manquantes ou invalides.
    pub async fn install_libraries(&self, profile: &InstallerProfile, libs_dir: &Path) -> Result<()> {
        for lib in &profile.libraries {
            let name = lib.get("name").and_then(Value::as_str).unwrap_or("");
            let art = lib.pointer("/downloads/artifact");
            let rel = match art.and_then(|a| a.get("path")).and_then(Value::as_str) {
                Some(p) if !p.is_empty() => p.to_string(),
                _ => maven_path(name)?,
            };
            check_rel(&rel)?;
            let sha1 = art.and_then(|a| a.get("sha1")).and_then(Value::as_str).filter(|s| !s.is_empty());
            let dest = libs_dir.join(&rel);
            if file_matches(&dest, sha1) {
                continue;
            }
            let url = art.and_then(|a| a.get("url")).and_then(Value::as_str).unwrap_or("");
            let bytes = if url.is_empty() {
                profile.read_installer_entry(&format!("maven/{rel}"))?
            } else {
                self.get_bytes(url).await?
            };
            if bytes.is_empty() {
                return Err(Error::Network(format!("fichier vide pour {name}")));
            }
            if let Some(expected) = sha1 {
                let actual = sha1_hex(&bytes);
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(Error::Integrity { expected: expected.to_lowercase(), actual });
                }
            }
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            super::write_atomic(&dest, &bytes).await?;
        }
        Ok(())
    }
}

fn file_matches(path: &Path, sha1: Option<&str>) -> bool {
    let Ok(data) = std::fs::read(path) else { return false };
    if data.is_empty() {
        return false;
    }
    sha1.is_none_or(|e| sha1_hex(&data).eq_ignore_ascii_case(e))
}

/// Versions NeoForge (client par défaut).
pub async fn list_versions(minecraft: &str) -> Result<Vec<LoaderVersion>> {
    NeoForgeClient::new().list_versions(minecraft).await
}

/// Version stable la plus récente (client par défaut).
pub async fn latest_stable(minecraft: &str) -> Result<String> {
    NeoForgeClient::new().latest_stable(minecraft).await
}

/// Téléchargement de l'installeur (client par défaut).
pub async fn download_installer(version: &str, dest: &Path) -> Result<()> {
    NeoForgeClient::new().download_installer(version, dest).await
}

// ---------------------------------------------------------------------------------------------
// Installeur
// ---------------------------------------------------------------------------------------------

mod installer;
mod process;

pub use installer::*;
pub use process::*;

#[cfg(test)]
mod tests;
