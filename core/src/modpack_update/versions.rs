//! Versions d'un modpack installé, pour en changer à la volée (menu « Version du modpack »).
//!
//! Toutes les versions compatibles avec l'instance (même Minecraft, même loader : [`apply`] refuse les autres), plus
//! récentes ou plus anciennes, pré-versions comprises, de la plus récente à la plus ancienne. La version installée est
//! marquée ; absente de la liste filtrée, elle est ajoutée si l'API la connaît encore.

use super::*;
use crate::providers::curseforge_api::CfFile;
use crate::providers::modrinth_api::Version;

/// Une version du modpack installé, proposée dans le menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct ModpackVersion {
    /// Identifiant à passer à `modpack_update_apply` (Modrinth : id de version ; CurseForge : id de fichier).
    pub version_id: String,
    /// Nom affiché (« Mon pack 1.4.2 »).
    pub name: String,
    /// Numéro de version (« 1.4.2 » ; CurseForge : le nom affiché).
    pub version_number: String,
    /// Date de publication ISO 8601.
    pub published: String,
    /// `release`, `beta` ou `alpha`.
    pub channel: String,
    /// Version actuellement installée.
    pub installed: bool,
}

/// Versions du modpack de `inst`, de la plus récente à la plus ancienne. Vide : instance sans origine de modpack,
/// source inconnue, ou CurseForge sans clé d'API. Erreur réseau : `Err`.
pub async fn versions(p: &Providers, inst: &Instance) -> Result<Vec<ModpackVersion>> {
    let Some(pack) = inst.pack.as_ref() else {
        return Ok(vec![]);
    };
    let mut list = match pack.source.as_str() {
        "modrinth" => modrinth_versions(p, inst, pack).await?,
        "curseforge" => curseforge_versions(p, inst, pack).await?,
        _ => return Ok(vec![]),
    };
    // Dates ISO 8601 : l'ordre des chaînes est l'ordre chronologique.
    list.sort_by(|a, b| b.published.cmp(&a.published));
    Ok(list)
}

fn loader_filter(inst: &Instance) -> Option<Loader> {
    Some(inst.loader.loader).filter(|l| *l != Loader::Vanilla)
}

fn from_modrinth(v: &Version, installed_id: &str) -> ModpackVersion {
    let channel = if v.version_type.is_empty() { "release".to_string() } else { v.version_type.clone() };
    ModpackVersion {
        version_id: v.id.clone(),
        name: if v.name.trim().is_empty() { v.version_number.clone() } else { v.name.clone() },
        version_number: v.version_number.clone(),
        published: v.date_published.clone(),
        channel,
        installed: v.id == installed_id,
    }
}

async fn modrinth_versions(p: &Providers, inst: &Instance, pack: &PackOrigin) -> Result<Vec<ModpackVersion>> {
    let list =
        browse::modrinth_versions(p, &pack.project_id, BrowseKind::Modpack, Some(&inst.minecraft), loader_filter(inst))
            .await?;
    let mut out: Vec<ModpackVersion> =
        list.iter().filter(|v| !v.files.is_empty()).map(|v| from_modrinth(v, &pack.version_id)).collect();
    if !out.iter().any(|v| v.installed) {
        match p.modrinth.version(&pack.version_id).await {
            Ok(v) => out.push(from_modrinth(&v, &pack.version_id)),
            Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn from_curseforge(f: &CfFile, installed_id: u64) -> ModpackVersion {
    let name = if f.display_name.trim().is_empty() { f.file_name.clone() } else { f.display_name.clone() };
    // `releaseType` : 1 release, 2 beta, 3 alpha (0 : inconnu, traité comme une release).
    let channel = match f.release_type {
        2 => "beta",
        3 => "alpha",
        _ => "release",
    };
    ModpackVersion {
        version_id: f.id.to_string(),
        version_number: name.clone(),
        name,
        published: f.file_date.clone(),
        channel: channel.to_string(),
        installed: f.id == installed_id,
    }
}

async fn curseforge_versions(p: &Providers, inst: &Instance, pack: &PackOrigin) -> Result<Vec<ModpackVersion>> {
    let (Ok(mod_id), Ok(file_id)) = (pack.project_id.parse::<u64>(), pack.version_id.parse::<u64>()) else {
        return Ok(vec![]);
    };
    if !p.cf.has_key() {
        return Ok(vec![]);
    }
    let list =
        browse::cf_versions(p, &pack.project_id, BrowseKind::Modpack, Some(&inst.minecraft), loader_filter(inst))
            .await?;
    let mut out: Vec<ModpackVersion> =
        list.iter().filter(|f| !f.is_server_pack && f.url().is_some()).map(|f| from_curseforge(f, file_id)).collect();
    if !out.iter().any(|v| v.installed) {
        match p.cf.file(mod_id, file_id).await {
            Ok(f) => out.push(from_curseforge(&f, file_id)),
            Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}
