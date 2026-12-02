//! Profil de l'installeur NeoForge : lecture du jar et `version.json`.

use super::*;
use crate::loader::fabric::{InstalledProfile, MergedVersion};
use crate::loader::installer_zip::{open_checked, read_entry};
use crate::mojang::versions::VersionJson;
use crate::types::{Error, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct DataEntry {
    #[serde(default)]
    pub client: String,
    #[serde(default)]
    pub server: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Processor {
    /// Absent : tous les côtés.
    #[serde(default)]
    pub sides: Option<Vec<String>>,
    /// Coordonnées Maven du jar principal.
    pub jar: String,
    #[serde(default)]
    pub classpath: Vec<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Fichier (templaté) -> sha1 attendu (entre apostrophes).
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
}

impl Processor {
    pub fn runs_on_client(&self) -> bool {
        self.sides.as_ref().is_none_or(|s| s.iter().any(|x| x == "client"))
    }
}

#[derive(Debug, Clone)]
pub struct InstallerProfile {
    pub installer_path: PathBuf,
    /// Identifiant du profil (`neoforge-21.1.77`).
    pub id: String,
    pub minecraft: String,
    pub data: BTreeMap<String, DataEntry>,
    pub processors: Vec<Processor>,
    /// Libraries de l'installeur (JSON brut).
    pub libraries: Vec<Value>,
    /// `version.json` du profil.
    pub version_json: Value,
}

impl InstallerProfile {
    pub(super) fn open(&self) -> Result<zip::ZipArchive<std::fs::File>> {
        open_checked(&self.installer_path)
    }

    /// Lit une entrée de l'installeur (taille bornée, nom sûr).
    pub fn read_installer_entry(&self, name: &str) -> Result<Vec<u8>> {
        read_entry(&mut self.open()?, name, MAX_ENTRY_BYTES)
    }
}

/// Lit `install_profile.json` et `version.json` du jar installeur (zip sûr, tailles bornées).
pub fn parse_installer(jar: &Path) -> Result<InstallerProfile> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)]
        version: String,
        #[serde(default)]
        minecraft: String,
        #[serde(default)]
        json: Option<String>,
        #[serde(default)]
        data: BTreeMap<String, DataEntry>,
        #[serde(default)]
        processors: Vec<Processor>,
        #[serde(default)]
        libraries: Vec<Value>,
    }
    let mut ar = open_checked(jar)?;
    let raw: Raw = serde_json::from_slice(&read_entry(&mut ar, "install_profile.json", MAX_JSON_BYTES)?)
        .map_err(|e| Error::Invalid(format!("install_profile.json invalide : {e}")))?;
    let json_name = raw.json.as_deref().unwrap_or("/version.json").to_string();
    let version_json: Value = serde_json::from_slice(&read_entry(&mut ar, &json_name, MAX_JSON_BYTES)?)
        .map_err(|e| Error::Invalid(format!("version.json invalide : {e}")))?;
    let id = version_json.get("id").and_then(Value::as_str).unwrap_or(&raw.version).to_string();
    if id.is_empty() {
        return Err(Error::Invalid("installeur sans identifiant de version".into()));
    }
    Ok(InstallerProfile {
        installer_path: jar.to_path_buf(),
        id,
        minecraft: raw.minecraft,
        data: raw.data,
        processors: raw.processors,
        libraries: raw.libraries,
        version_json,
    })
}

/// Écrit `<versions_dir>/<id>/<id>.json` (atomique).
pub async fn write_version_json(profile: &InstallerProfile, versions_dir: &Path) -> Result<InstalledProfile> {
    let id = &profile.id;
    if id.contains(['/', '\\']) || id.contains("..") {
        return Err(Error::Invalid(format!("identifiant de profil invalide « {id} »")));
    }
    let dir = versions_dir.join(id);
    tokio::fs::create_dir_all(&dir).await?;
    let json_path = dir.join(format!("{id}.json"));
    let body = serde_json::to_vec_pretty(&profile.version_json).map_err(|e| Error::Other(e.to_string()))?;
    crate::loader::write_atomic(&json_path, &body).await?;
    Ok(InstalledProfile { id: id.clone(), json_path })
}

/// Fusion du `version.json` NeoForge avec le JSON vanilla (même résultat que Fabric/Quilt).
pub fn merge_with_vanilla(vanilla: &VersionJson, profile: &InstallerProfile) -> MergedVersion {
    crate::loader::fabric::merge_with_vanilla(vanilla, &profile.version_json)
}

// ---------------------------------------------------------------------------------------------
// Processeurs
// ---------------------------------------------------------------------------------------------
