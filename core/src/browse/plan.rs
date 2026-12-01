//! Planification d'une installation : fichier principal et dépendances obligatoires.

use super::*;
use crate::mods::{self};
use crate::providers::curseforge_api::{self as cfapi, CfFile};
use crate::providers::modrinth_api::Version;
use crate::types::{Error, Loader, Result};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone)]
pub(crate) struct Planned {
    pub(crate) source: BrowseSource,
    pub(crate) project_id: String,
    /// Identifiant de la version (Modrinth) ou du fichier (CurseForge) choisi.
    pub(crate) version_id: String,
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) size: u64,
    pub(crate) sha1: String,
    pub(crate) sha512: String,
}

pub(super) fn check_name(name: &str, ext: &str) -> Result<()> {
    mods::validate_file_name(name)?;
    if !name.to_ascii_lowercase().ends_with(ext) {
        return Err(invalid(format!("type de fichier inattendu ({name}) : {ext} attendu")));
    }
    Ok(())
}

pub(crate) fn plan_modrinth(p: &Providers, v: &Version, ext: &str) -> Result<Planned> {
    let f = v
        .files
        .iter()
        .find(|f| f.primary && f.filename.to_ascii_lowercase().ends_with(ext))
        .or_else(|| v.files.iter().find(|f| f.filename.to_ascii_lowercase().ends_with(ext)))
        .ok_or_else(|| Error::NotFound(format!("aucun fichier {ext} dans cette version")))?;
    check_name(&f.filename, ext)?;
    check_url(&f.url, BrowseSource::Modrinth, p.allow_loopback)?;
    Ok(Planned {
        source: BrowseSource::Modrinth,
        project_id: v.project_id.clone(),
        version_id: v.id.clone(),
        name: f.filename.clone(),
        url: f.url.clone(),
        size: f.size,
        sha1: f.hashes.sha1.to_ascii_lowercase(),
        sha512: f.hashes.sha512.to_ascii_lowercase(),
    })
}

pub(super) const NOT_DOWNLOADABLE: &str = "ce fichier ne peut pas être téléchargé par Cubelink : l'auteur a désactivé la distribution par des applications tierces. Ouvre-le sur CurseForge.";

pub(crate) fn plan_cf(p: &Providers, f: &CfFile, mod_id: u64, ext: &str) -> Result<Planned> {
    let url = f.url().ok_or_else(|| invalid(NOT_DOWNLOADABLE))?;
    check_name(&f.file_name, ext)?;
    check_url(url, BrowseSource::Curseforge, p.allow_loopback)?;
    Ok(Planned {
        source: BrowseSource::Curseforge,
        project_id: if f.mod_id != 0 { f.mod_id } else { mod_id }.to_string(),
        version_id: f.id.to_string(),
        name: f.file_name.clone(),
        url: url.to_string(),
        size: f.file_length,
        sha1: f.sha1(),
        sha512: String::new(),
    })
}

/// Version choisie (ou la plus récente compatible) puis fichier à télécharger.
pub(super) async fn plan_main(
    p: &Providers,
    input: &BrowseInstallInput,
    mc: Option<&str>,
    loader: Option<Loader>,
    ext: &str,
) -> Result<(Planned, Vec<DepRef>)> {
    let (mc, loader) = if input.kind == BrowseKind::Modpack { (None, None) } else { (mc, loader) };
    match input.source {
        BrowseSource::Modrinth => {
            let v = match input.version_id.as_deref() {
                Some(vid) => {
                    safe_token(vid, "identifiant de version")?;
                    p.modrinth.version(vid).await?
                }
                None => modrinth_versions(p, &input.id, input.kind, mc, loader)
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| no_compatible(mc, loader))?,
            };
            let deps = v
                .dependencies
                .iter()
                .filter(|d| d.dependency_type == "required")
                .map(|d| DepRef::Modrinth { project_id: d.project_id.clone(), version_id: d.version_id.clone() })
                .collect();
            Ok((plan_modrinth(p, &v, ext)?, deps))
        }
        BrowseSource::Curseforge => {
            let mod_id = parse_id(&input.id)?;
            let f = match input.version_id.as_deref() {
                Some(vid) => p.cf.file(mod_id, parse_id(vid)?).await?,
                None => cf_versions(p, &input.id, input.kind, mc, loader)
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| no_compatible(mc, loader))?,
            };
            let deps = f
                .dependencies
                .iter()
                .filter(|d| d.relation_type == cfapi::REL_REQUIRED)
                .map(|d| DepRef::Curseforge(d.mod_id))
                .collect();
            Ok((plan_cf(p, &f, mod_id, ext)?, deps))
        }
    }
}

pub(crate) fn no_compatible(mc: Option<&str>, loader: Option<Loader>) -> Error {
    let l = accepted(loader).join("/");
    Error::NotFound(format!(
        "aucune version compatible avec Minecraft {} ({})",
        mc.unwrap_or("?"),
        if l.is_empty() { "tout loader" } else { &l }
    ))
}

#[derive(Debug, Clone)]
pub(super) enum DepRef {
    Modrinth { project_id: Option<String>, version_id: Option<String> },
    Curseforge(u64),
}

/// Dépendances obligatoires, de proche en proche (profondeur et nombre bornés). Les échecs vont dans `missing`.
pub(super) async fn plan_deps(
    p: &Providers,
    first: Vec<DepRef>,
    mc: Option<&str>,
    loader: Option<Loader>,
    game_dir: &Path,
    seen: &mut HashSet<String>,
    missing: &mut Vec<String>,
) -> Vec<Planned> {
    let mut out = Vec::new();
    let mut queue: Vec<(DepRef, u32)> = first.into_iter().map(|d| (d, 0)).collect();
    while let Some((dep, depth)) = queue.pop() {
        if out.len() + seen.len() > MAX_FILES * 2 {
            break;
        }
        let (key, label) = match &dep {
            DepRef::Modrinth { project_id: Some(pid), .. } => {
                (format!("modrinth:{pid}"), format!("dépendance Modrinth {pid}"))
            }
            DepRef::Modrinth { version_id: Some(vid), .. } => {
                (format!("modrinth-v:{vid}"), format!("dépendance Modrinth (version {vid})"))
            }
            DepRef::Modrinth { .. } => continue,
            DepRef::Curseforge(id) => (format!("curseforge:{id}"), format!("dépendance CurseForge {id}")),
        };
        if !seen.insert(key) {
            continue;
        }
        let already = match &dep {
            DepRef::Modrinth { project_id: Some(pid), .. } => installed_project(game_dir, "modrinth", pid),
            DepRef::Curseforge(id) => installed_project(game_dir, "curseforge", &id.to_string()),
            _ => false,
        };
        if already {
            continue;
        }
        let r: Result<(Planned, Vec<DepRef>)> = async {
            match &dep {
                DepRef::Modrinth { project_id, version_id } => {
                    let v = match (version_id, project_id) {
                        (Some(vid), _) => p.modrinth.version(vid).await?,
                        (None, Some(pid)) => modrinth_versions(p, pid, BrowseKind::Mod, mc, loader)
                            .await?
                            .into_iter()
                            .next()
                            .ok_or_else(|| no_compatible(mc, loader))?,
                        _ => return Err(invalid("dépendance sans identifiant")),
                    };
                    let next = v
                        .dependencies
                        .iter()
                        .filter(|d| d.dependency_type == "required")
                        .map(|d| DepRef::Modrinth {
                            project_id: d.project_id.clone(),
                            version_id: d.version_id.clone(),
                        })
                        .collect();
                    Ok((plan_modrinth(p, &v, ".jar")?, next))
                }
                DepRef::Curseforge(id) => {
                    let f = cf_versions(p, &id.to_string(), BrowseKind::Mod, mc, loader)
                        .await?
                        .into_iter()
                        .next()
                        .ok_or_else(|| no_compatible(mc, loader))?;
                    let next = f
                        .dependencies
                        .iter()
                        .filter(|d| d.relation_type == cfapi::REL_REQUIRED)
                        .map(|d| DepRef::Curseforge(d.mod_id))
                        .collect();
                    Ok((plan_cf(p, &f, *id, ".jar")?, next))
                }
            }
        }
        .await;
        match r {
            Ok((pl, next)) => {
                if depth < 4 {
                    queue.extend(next.into_iter().map(|d| (d, depth + 1)));
                }
                out.push(pl);
            }
            Err(e) => {
                tracing::warn!("{label} non résolue : {e}");
                missing.push(label);
            }
        }
    }
    out
}
