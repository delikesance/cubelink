//! Installation d'un profil de loader (Fabric, Quilt) : libraries vérifiées, puis JSON de profil.

use std::path::Path;

use serde_json::Value;

use super::fabric::InstalledProfile;
use crate::mojang::libraries::maven_path;
use crate::mojang::versions::sha1_hex;
use crate::types::{Error, Result};

/// Écrit `<versions_dir>/<id>/<id>.json` (atomique) et télécharge les libraries manquantes ou invalides.
pub(super) async fn install_profile(
    http: &reqwest::Client,
    maven_url: &str,
    profile: &Value,
    libs_dir: &Path,
    versions_dir: &Path,
) -> Result<InstalledProfile> {
    let id = profile.get("id").and_then(Value::as_str).ok_or_else(|| Error::Invalid("profil sans `id`".into()))?;
    if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
        return Err(Error::Invalid(format!("identifiant de profil invalide « {id} »")));
    }
    let libraries = profile.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();

    // Libraries d'abord : le JSON n'apparaît que si tout est présent.
    for lib in &libraries {
        ensure_library(http, maven_url, lib, libs_dir).await?;
    }

    let dir = versions_dir.join(id);
    tokio::fs::create_dir_all(&dir).await?;
    let json_path = dir.join(format!("{id}.json"));
    let body = serde_json::to_vec_pretty(profile).map_err(|e| Error::Other(e.to_string()))?;
    super::write_atomic(&json_path, &body).await?;
    Ok(InstalledProfile { id: id.to_string(), json_path })
}

async fn ensure_library(http: &reqwest::Client, maven_url: &str, lib: &Value, libs_dir: &Path) -> Result<()> {
    let name = lib.get("name").and_then(Value::as_str).ok_or_else(|| Error::Invalid("library sans `name`".into()))?;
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
        _ => maven_url.to_string(),
    };
    let base = if base.ends_with('/') { base } else { format!("{base}/") };
    let bytes = crate::mojang::versions::get_bytes(http, &format!("{base}{rel}")).await?;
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
