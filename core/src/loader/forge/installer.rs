//! Lecture de l'installeur Forge (deux ères), jar universel et installation.

use super::*;
use crate::loader::fabric::{InstalledProfile, MergedVersion};
use crate::loader::installer_zip::{check_rel, open_checked, read_entry};
use crate::loader::neoforge::{self, NeoForgeClient};
use crate::mojang::libraries::maven_path;
use crate::mojang::versions::VersionJson;
use crate::types::{Error, Result};
use serde_json::Value;
use std::path::Path;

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
