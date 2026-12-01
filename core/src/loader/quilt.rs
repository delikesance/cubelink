//! Tâche L3 : installation du loader Quilt (même flux que `fabric.rs`).
//!
//! Flux : `list_loader_versions` -> `fetch_profile` -> `install` -> `merge_with_vanilla`.
//! Les types `LoaderVersion`, `MergedVersion` et `InstalledProfile` sont ceux de Fabric.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

pub use super::fabric::{InstalledProfile, LoaderVersion, MergedVersion};
use super::profile_install::install_profile;
use crate::mojang::versions::VersionJson;
use crate::types::{Error, Result};

pub const DEFAULT_META_URL: &str = "https://meta.quiltmc.org";
const DEFAULT_MAVEN_URL: &str = "https://maven.quiltmc.org/repository/release/";

/// Version stable la plus récente (liste triée de la plus récente à la plus ancienne).
pub fn latest_stable(versions: &[LoaderVersion]) -> Option<&LoaderVersion> {
    versions.iter().find(|v| v.stable)
}

pub struct QuiltClient {
    http: reqwest::Client,
    meta_url: String,
}

impl Default for QuiltClient {
    fn default() -> Self {
        Self::new()
    }
}

fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl QuiltClient {
    pub fn new() -> Self {
        Self::with_meta_url(DEFAULT_META_URL)
    }

    /// `meta_url` : base sans `/v3` (ex. `https://meta.quiltmc.org`).
    pub fn with_meta_url(url: impl Into<String>) -> Self {
        Self { http: crate::http::client(), meta_url: url.into().trim_end_matches('/').to_string() }
    }

    async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        crate::mojang::versions::get_bytes(&self.http, url).await
    }

    /// Versions du loader compatibles avec `minecraft`, de la plus récente à la plus ancienne.
    pub async fn list_loader_versions(&self, minecraft: &str) -> Result<Vec<LoaderVersion>> {
        #[derive(Deserialize)]
        struct Entry {
            loader: Inner,
        }
        #[derive(Deserialize)]
        struct Inner {
            version: String,
        }
        let url = format!("{}/v3/versions/loader/{}", self.meta_url, encode_segment(minecraft));
        let bytes = self.get_bytes(&url).await.map_err(|e| match e {
            Error::NotFound(_) => Error::NotFound(format!("Minecraft {minecraft} pour Quilt")),
            other => other,
        })?;
        let entries: Vec<Entry> =
            serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("liste Quilt invalide : {e}")))?;
        // L'API Quilt n'a pas de drapeau `stable` : un suffixe `-beta.N`/`-rc.N` marque une préversion.
        Ok(entries
            .into_iter()
            .map(|e| LoaderVersion { stable: !e.loader.version.contains('-'), version: e.loader.version })
            .collect())
    }

    /// JSON de profil de version (`quilt-loader-<loader>-<minecraft>`).
    pub async fn fetch_profile(&self, minecraft: &str, loader_version: &str) -> Result<Value> {
        let url = format!(
            "{}/v3/versions/loader/{}/{}/profile/json",
            self.meta_url,
            encode_segment(minecraft),
            encode_segment(loader_version)
        );
        let bytes = self.get_bytes(&url).await.map_err(|e| match e {
            Error::NotFound(_) => Error::NotFound(format!("Quilt {loader_version} pour Minecraft {minecraft}")),
            other => other,
        })?;
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("profil Quilt invalide : {e}")))?;
        if v.get("id").and_then(Value::as_str).is_none() {
            return Err(Error::Network("profil Quilt sans `id`".into()));
        }
        Ok(v)
    }

    /// Écrit `<versions_dir>/<id>/<id>.json` (atomique) et télécharge les libraries manquantes ou invalides.
    pub async fn install(&self, profile: &Value, libs_dir: &Path, versions_dir: &Path) -> Result<InstalledProfile> {
        install_profile(&self.http, DEFAULT_MAVEN_URL, profile, libs_dir, versions_dir).await
    }
}

/// Liste des versions du loader (client par défaut).
pub async fn list_loader_versions(minecraft: &str) -> Result<Vec<LoaderVersion>> {
    QuiltClient::new().list_loader_versions(minecraft).await
}

/// Profil de version (client par défaut).
pub async fn fetch_profile(minecraft: &str, loader_version: &str) -> Result<Value> {
    QuiltClient::new().fetch_profile(minecraft, loader_version).await
}

/// Installation (client par défaut).
pub async fn install(profile: &Value, libs_dir: &Path, versions_dir: &Path) -> Result<InstalledProfile> {
    QuiltClient::new().install(profile, libs_dir, versions_dir).await
}

/// Fusion profil Quilt + JSON vanilla (mêmes règles que Fabric).
pub fn merge_with_vanilla(vanilla: &VersionJson, profile: &Value) -> MergedVersion {
    super::fabric::merge_with_vanilla(vanilla, profile)
}

#[cfg(test)]
mod tests;
