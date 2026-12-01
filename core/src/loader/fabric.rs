//! Tâche L2 : installation du loader Fabric (modèle pour Quilt/Forge/NeoForge).
//!
//! Flux : `list_loader_versions` -> `fetch_profile` -> `install` (écrit le JSON de profil et
//! télécharge les libraries) -> `merge_with_vanilla` (consommé par la construction de la ligne de commande).

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::mojang::libraries::maven_path;
use crate::mojang::versions::{sha1_hex, AssetIndexRef, JavaVersion, VersionDownloads, VersionJson};
use crate::types::{Error, Result};

pub const DEFAULT_META_URL: &str = "https://meta.fabricmc.net";
const DEFAULT_MAVEN_URL: &str = "https://maven.fabricmc.net/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderVersion {
    pub version: String,
    pub stable: bool,
}

/// Version stable la plus récente (la liste de Fabric est triée de la plus récente à la plus ancienne).
pub fn latest_stable(versions: &[LoaderVersion]) -> Option<&LoaderVersion> {
    versions.iter().find(|v| v.stable)
}

/// Résultat de la fusion profil loader + JSON vanilla.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedVersion {
    /// Identifiant du profil loader (ex. `fabric-loader-0.16.5-1.21.1`).
    pub id: String,
    /// Version vanilla parente (`inheritsFrom`, sinon l'id vanilla).
    pub inherits_from: String,
    /// `mainClass` du loader.
    pub main_class: String,
    pub asset_index: AssetIndexRef,
    pub downloads: VersionDownloads,
    /// JSON brut : libraries du loader d'abord, puis vanilla, sans doublon de `name` (première occurrence gardée).
    pub libraries: Vec<Value>,
    /// Arguments JVM : vanilla puis loader (entrées brutes, chaînes ou objets à règles).
    pub jvm_args: Vec<Value>,
    /// Arguments de jeu : vanilla puis loader.
    pub game_args: Vec<Value>,
    /// Ancien format (< 1.13) du JSON vanilla, conservé tel quel.
    pub minecraft_arguments: Option<String>,
    pub java_version: Option<JavaVersion>,
}

/// Profil installé sur disque.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledProfile {
    pub id: String,
    pub json_path: PathBuf,
}

pub struct FabricClient {
    http: reqwest::Client,
    meta_url: String,
}

impl Default for FabricClient {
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

impl FabricClient {
    pub fn new() -> Self {
        Self::with_meta_url(DEFAULT_META_URL)
    }

    /// `meta_url` : base sans `/v2` (ex. `https://meta.fabricmc.net`).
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
            #[serde(default)]
            stable: bool,
        }
        let url = format!("{}/v2/versions/loader/{}", self.meta_url, encode_segment(minecraft));
        let bytes = self.get_bytes(&url).await.map_err(|e| match e {
            Error::NotFound(_) => Error::NotFound(format!("Minecraft {minecraft} pour Fabric")),
            other => other,
        })?;
        let entries: Vec<Entry> =
            serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("liste Fabric invalide : {e}")))?;
        Ok(entries.into_iter().map(|e| LoaderVersion { version: e.loader.version, stable: e.loader.stable }).collect())
    }

    /// JSON de profil de version (`fabric-loader-<loader>-<minecraft>`).
    pub async fn fetch_profile(&self, minecraft: &str, loader_version: &str) -> Result<Value> {
        let url = format!(
            "{}/v2/versions/loader/{}/{}/profile/json",
            self.meta_url,
            encode_segment(minecraft),
            encode_segment(loader_version)
        );
        let bytes = self.get_bytes(&url).await.map_err(|e| match e {
            Error::NotFound(_) => Error::NotFound(format!("Fabric {loader_version} pour Minecraft {minecraft}")),
            other => other,
        })?;
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("profil Fabric invalide : {e}")))?;
        if v.get("id").and_then(Value::as_str).is_none() {
            return Err(Error::Network("profil Fabric sans `id`".into()));
        }
        Ok(v)
    }

    /// Écrit `<versions_dir>/<id>/<id>.json` (atomique) et télécharge les libraries manquantes ou invalides.
    pub async fn install(&self, profile: &Value, libs_dir: &Path, versions_dir: &Path) -> Result<InstalledProfile> {
        let id = profile.get("id").and_then(Value::as_str).ok_or_else(|| Error::Invalid("profil sans `id`".into()))?;
        if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
            return Err(Error::Invalid(format!("identifiant de profil invalide « {id} »")));
        }
        let libraries = profile.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();

        // Libraries d'abord : le JSON n'apparaît que si tout est présent.
        for lib in &libraries {
            self.ensure_library(lib, libs_dir).await?;
        }

        let dir = versions_dir.join(id);
        tokio::fs::create_dir_all(&dir).await?;
        let json_path = dir.join(format!("{id}.json"));
        let body = serde_json::to_vec_pretty(profile).map_err(|e| Error::Other(e.to_string()))?;
        super::write_atomic(&json_path, &body).await?;
        Ok(InstalledProfile { id: id.to_string(), json_path })
    }

    async fn ensure_library(&self, lib: &Value, libs_dir: &Path) -> Result<()> {
        let name =
            lib.get("name").and_then(Value::as_str).ok_or_else(|| Error::Invalid("library sans `name`".into()))?;
        let rel = maven_path(name)?;
        if rel.split('/').any(|s| s == "..") {
            return Err(Error::Invalid(format!("chemin de library invalide « {name} »")));
        }
        let sha1 = lib.get("sha1").and_then(Value::as_str).filter(|s| !s.is_empty());
        let dest = libs_dir.join(&rel);

        if is_valid(&dest, sha1).await {
            return Ok(());
        }

        let base = match lib.get("url").and_then(Value::as_str) {
            Some(u) if !u.is_empty() => u.to_string(),
            _ => DEFAULT_MAVEN_URL.to_string(),
        };
        let base = if base.ends_with('/') { base } else { format!("{base}/") };
        let bytes = self.get_bytes(&format!("{base}{rel}")).await?;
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
        super::write_atomic(&dest, &bytes).await
    }
}

/// Fichier présent, non vide et, si `sha1` est fourni, de même empreinte.
async fn is_valid(path: &Path, sha1: Option<&str>) -> bool {
    let Ok(data) = tokio::fs::read(path).await else { return false };
    if data.is_empty() {
        return false;
    }
    match sha1 {
        Some(expected) => sha1_hex(&data).eq_ignore_ascii_case(expected),
        None => true,
    }
}

/// Liste des versions du loader (client par défaut).
pub async fn list_loader_versions(minecraft: &str) -> Result<Vec<LoaderVersion>> {
    FabricClient::new().list_loader_versions(minecraft).await
}

/// Profil de version (client par défaut).
pub async fn fetch_profile(minecraft: &str, loader_version: &str) -> Result<Value> {
    FabricClient::new().fetch_profile(minecraft, loader_version).await
}

/// Installation (client par défaut).
pub async fn install(profile: &Value, libs_dir: &Path, versions_dir: &Path) -> Result<InstalledProfile> {
    FabricClient::new().install(profile, libs_dir, versions_dir).await
}

fn arg_list(args: Option<&Value>, key: &str) -> Vec<Value> {
    args.and_then(|a| a.get(key)).and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Fusionne le profil loader avec le JSON vanilla : `mainClass` du loader, libraries du loader puis
/// vanilla (dédoublonnées par `name`), arguments jvm/game vanilla puis loader.
pub fn merge_with_vanilla(vanilla: &VersionJson, profile: &Value) -> MergedVersion {
    let id = profile.get("id").and_then(Value::as_str).unwrap_or(&vanilla.id).to_string();
    let inherits_from = profile.get("inheritsFrom").and_then(Value::as_str).unwrap_or(&vanilla.id).to_string();
    let main_class = profile
        .get("mainClass")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| vanilla.main_class.clone());

    let loader_libs = profile.get("libraries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut libraries: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for lib in loader_libs.iter().chain(vanilla.libraries.iter()) {
        match lib.get("name").and_then(Value::as_str) {
            Some(n) if !seen.insert(n.to_string()) => {}
            _ => libraries.push(lib.clone()),
        }
    }

    let p_args = profile.get("arguments");
    let mut jvm_args = arg_list(vanilla.arguments.as_ref(), "jvm");
    jvm_args.extend(arg_list(p_args, "jvm"));
    let mut game_args = arg_list(vanilla.arguments.as_ref(), "game");
    game_args.extend(arg_list(p_args, "game"));

    MergedVersion {
        id,
        inherits_from,
        main_class,
        asset_index: vanilla.asset_index.clone(),
        downloads: vanilla.downloads.clone(),
        libraries,
        jvm_args,
        game_args,
        minecraft_arguments: vanilla.minecraft_arguments.clone(),
        java_version: vanilla.java_version.clone(),
    }
}

#[cfg(test)]
mod tests;
