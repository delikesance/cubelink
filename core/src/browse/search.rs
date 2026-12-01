//! Recherche et liste des versions d'un projet.

use super::*;
use crate::providers::curseforge_api::{self as cfapi, CfFile};
use crate::providers::modrinth_api::{SearchFilters, Version};
use crate::types::{Loader, Result};

pub async fn search(p: &Providers, q: &BrowseQuery) -> Result<BrowsePage> {
    let limit = q.limit.clamp(1, 50);
    let loader = if q.kind.uses_loader() { parse_loader(q.loader.as_deref())? } else { None };
    let mc = clean_minecraft(q.minecraft.as_deref())?;
    let sort = clean_sort(q.sort.as_deref())?;
    let query = q.query.trim();
    if query.chars().count() > 200 {
        return Err(invalid("recherche trop longue"));
    }
    let acc = search_loaders(q.kind, loader);
    match q.source {
        BrowseSource::Modrinth => {
            let f = SearchFilters {
                minecraft_version: mc,
                loaders: acc.iter().map(|s| s.to_string()).collect(),
                project_type: Some(q.kind.as_str().to_string()),
                limit: Some(limit),
                offset: Some(q.offset),
                sort: sort.map(str::to_string),
            };
            let r = p.modrinth.search(query, &f).await?;
            let hits = r
                .hits
                .into_iter()
                .map(|h| BrowseHit {
                    source: BrowseSource::Modrinth,
                    page_url: format!(
                        "https://modrinth.com/{}/{}",
                        q.kind.as_str(),
                        if h.slug.is_empty() { &h.project_id } else { &h.slug }
                    ),
                    id: h.project_id,
                    kind: q.kind,
                    name: h.title,
                    summary: h.description,
                    author: h.author,
                    icon_url: h.icon_url.filter(|u| !u.is_empty()),
                    downloads: h.downloads,
                    downloadable: true,
                })
                .collect();
            Ok(BrowsePage { hits, total: r.total_hits.min(u32::MAX as u64) as u32 })
        }
        BrowseSource::Curseforge => {
            // CurseForge n'accepte qu'un `modLoaderType` : sans filtre quand plusieurs loaders sont
            // acceptés (Quilt), comme pour les versions. Les résultats incluent alors du bruit
            // Forge/NeoForge, rejeté à l'installation (`loader_ok`). Deux requêtes fusionnées
            // fausseraient `total` et la pagination.
            let r =
                p.cf.search(
                    q.kind.cf_class(),
                    query,
                    mc.as_deref(),
                    server_loader(&acc, loader).and_then(cfapi::loader_type),
                    cfapi::sort_field(sort),
                    q.offset,
                    limit,
                )
                .await?;
            let total = r.pagination.map_or(r.data.len() as u64, |p| p.total_count).min(u32::MAX as u64) as u32;
            let hits = r
                .data
                .into_iter()
                .map(|m| BrowseHit {
                    source: BrowseSource::Curseforge,
                    page_url: m
                        .links
                        .and_then(|l| l.website_url)
                        .filter(|u| u.starts_with("https://"))
                        .unwrap_or_else(|| "https://www.curseforge.com/minecraft".to_string()),
                    id: m.id.to_string(),
                    kind: q.kind,
                    name: m.name,
                    summary: m.summary,
                    author: m.authors.into_iter().next().map(|a| a.name).unwrap_or_default(),
                    icon_url: m
                        .logo
                        .and_then(|l| l.thumbnail_url.or(l.url))
                        .filter(|u| u.starts_with("https://") || u.starts_with("http://")),
                    downloads: m.download_count.max(0.0) as u64,
                    downloadable: m.allow_mod_distribution != Some(false),
                })
                .collect();
            Ok(BrowsePage { hits, total })
        }
    }
}

// ---------- Versions ----------

pub(super) fn parse_id(id: &str) -> Result<u64> {
    id.trim().parse::<u64>().map_err(|_| invalid("identifiant CurseForge invalide"))
}

pub(crate) async fn modrinth_versions(
    p: &Providers,
    id: &str,
    kind: BrowseKind,
    mc: Option<&str>,
    loader: Option<Loader>,
) -> Result<Vec<Version>> {
    safe_token(id, "identifiant Modrinth")?;
    let loader = if kind.uses_loader() { loader } else { None };
    let acc = accepted(loader);
    let mut v = p.modrinth.project_versions(id, mc, server_loader(&acc, loader)).await?;
    v.retain(|x| mc_ok(&x.game_versions, mc) && loader_ok(&x.loaders, &acc));
    v.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(v)
}

pub(crate) async fn cf_versions(
    p: &Providers,
    id: &str,
    kind: BrowseKind,
    mc: Option<&str>,
    loader: Option<Loader>,
) -> Result<Vec<CfFile>> {
    let loader = if kind.uses_loader() { loader } else { None };
    let acc = accepted(loader);
    let mut v = p.cf.mod_files(parse_id(id)?, mc, server_loader(&acc, loader).and_then(cfapi::loader_type)).await?;
    v.retain(|x| mc_ok(&x.minecraft_versions(), mc) && loader_ok(&x.loaders(), &acc));
    Ok(v)
}

pub async fn versions(
    p: &Providers,
    source: &str,
    id: &str,
    kind: &str,
    minecraft: Option<&str>,
    loader: Option<&str>,
) -> Result<Vec<BrowseVersion>> {
    let (source, kind) = (BrowseSource::parse(source)?, BrowseKind::parse(kind)?);
    let loader = parse_loader(loader)?;
    let mc = clean_minecraft(minecraft)?;
    Ok(match source {
        BrowseSource::Modrinth => modrinth_versions(p, id, kind, mc.as_deref(), loader)
            .await?
            .into_iter()
            .map(|v| BrowseVersion {
                downloadable: !v.files.is_empty(),
                name: if v.name.trim().is_empty() { v.version_number.clone() } else { v.name.clone() },
                id: v.id,
                minecraft: v.game_versions,
                loaders: v.loaders,
                published: v.date_published,
            })
            .collect(),
        BrowseSource::Curseforge => cf_versions(p, id, kind, mc.as_deref(), loader)
            .await?
            .into_iter()
            .map(|f| BrowseVersion {
                downloadable: f.url().is_some(),
                name: if f.display_name.trim().is_empty() { f.file_name.clone() } else { f.display_name.clone() },
                minecraft: f.minecraft_versions(),
                loaders: f.loaders(),
                published: f.file_date.clone(),
                id: f.id.to_string(),
            })
            .collect(),
    })
}

// ---------- Plan d'installation ----------
