//! Résolution du paquet JRE auprès d'Adoptium.

use super::*;
use crate::types::{Error, Result};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Asset {
    binary: Binary,
}
#[derive(Deserialize)]
pub(super) struct Binary {
    package: Package,
}
#[derive(Deserialize)]
pub(super) struct Package {
    link: String,
    size: u64,
    checksum: String,
    #[serde(default)]
    name: Option<String>,
}

/// Interroge l'API Adoptium (URL de base par défaut).
pub async fn resolve_package(major: u32, os: &str, arch: &str) -> Result<JrePackage> {
    resolve_package_from(DEFAULT_ADOPTIUM_URL, major, os, arch).await
}

/// Version majeure réellement installable pour une exigence donnée. Mojang demande Java 16
/// pour Minecraft 1.17.x, mais Adoptium ne publie pas de JRE 16 : le JRE 17 lance 1.17 sans souci.
pub fn installable_major(required: u32) -> u32 {
    if required == 16 {
        17
    } else {
        required
    }
}

/// Variante à URL de base injectable (tests). Une exigence de Java 16 est servie par le JRE 17
/// (voir `installable_major`) : le `JrePackage` rendu porte alors `major == 17`.
pub async fn resolve_package_from(base_url: &str, major: u32, os: &str, arch: &str) -> Result<JrePackage> {
    let major = installable_major(major);
    if !SUPPORTED_MAJORS.contains(&major) {
        return Err(Error::Invalid(format!("version Java {major} non supportée (8, 17, 21, 25)")));
    }
    if !matches!(os, "windows" | "linux" | "mac") || !matches!(arch, "x64" | "aarch64") {
        return Err(Error::Invalid(format!("plateforme {os}/{arch} non supportée")));
    }
    let url = format!("{}/v3/assets/latest/{major}/hotspot", base_url.trim_end_matches('/'));
    let resp = crate::http::client()
        .get(&url)
        .query(&[("architecture", arch), ("image_type", "jre"), ("os", os)])
        .send()
        .await
        .map_err(net)?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::NotFound(format!("JRE {major} {os}/{arch}")));
    }
    if !status.is_success() {
        return Err(Error::Network(format!("Adoptium : HTTP {status}")));
    }
    let assets: Vec<Asset> = resp.json().await.map_err(net)?;
    let p =
        assets.into_iter().next().ok_or_else(|| Error::NotFound(format!("JRE {major} {os}/{arch}")))?.binary.package;
    let filename =
        p.name.filter(|n| !n.is_empty()).or_else(|| p.link.rsplit('/').next().map(str::to_owned)).unwrap_or_default();
    Ok(JrePackage { url: p.link, size: p.size, sha256: p.checksum.to_ascii_lowercase(), filename, major })
}
