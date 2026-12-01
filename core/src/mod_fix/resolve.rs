//! Recherche des candidats et résolution d'une dépendance ou d'une mise à jour.

use super::identify::{cf_hints, mr_hints, Ctx, Hints, Ident};
use super::names::{base_name, norm_slug};
use super::need::{compat_ok, meta_satisfies, Need};
use super::*;

#[derive(Clone)]
pub(super) struct Cand {
    pub(super) pl: Planned,
    pub(super) version: String,
    pub(super) hints: Hints,
}

pub(super) struct Found {
    pub(super) cand: Cand,
    pub(super) obj: StoredObject,
    pub(super) meta: Arc<JarMeta>,
}

pub(super) enum Outcome {
    Found(Box<Found>),
    /// Fichier non distribuable (page éventuelle).
    Closed(Option<String>),
    Nothing,
}

pub(super) async fn mr_cands(ctx: &Ctx<'_>, project: &str, limit: usize) -> Vec<Cand> {
    match browse::modrinth_versions(ctx.p, project, BrowseKind::Mod, Some(ctx.mc), ctx.loader_opt()).await {
        Ok(vs) => vs
            .iter()
            .filter_map(|v| {
                browse::plan_modrinth(ctx.p, v, ".jar").ok().map(|pl| Cand {
                    pl,
                    version: v.version_number.clone(),
                    hints: mr_hints(v),
                })
            })
            .take(limit)
            .collect(),
        Err(e) => {
            tracing::debug!("versions Modrinth de {project} : {e}");
            Vec::new()
        }
    }
}

/// Candidats CurseForge et présence d'un fichier non distribuable.
pub(super) async fn cf_cands(ctx: &Ctx<'_>, mod_id: u64, limit: usize) -> (Vec<Cand>, bool) {
    match browse::cf_versions(ctx.p, &mod_id.to_string(), BrowseKind::Mod, Some(ctx.mc), ctx.loader_opt()).await {
        Ok(fs) => {
            let closed = fs.iter().any(|f| f.url().is_none());
            let c = fs
                .iter()
                .filter_map(|f| {
                    browse::plan_cf(ctx.p, f, mod_id, ".jar").ok().map(|pl| Cand {
                        pl,
                        version: if f.display_name.trim().is_empty() {
                            f.file_name.clone()
                        } else {
                            f.display_name.clone()
                        },
                        hints: cf_hints(f),
                    })
                })
                .take(limit)
                .collect();
            (c, closed)
        }
        Err(e) => {
            tracing::debug!("fichiers CurseForge de {mod_id} : {e}");
            (Vec::new(), false)
        }
    }
}

/// Télécharge les candidats dans le magasin (le plus récent d'abord) et garde le premier qui convient.
pub(super) async fn try_cands(ctx: &Ctx<'_>, cands: Vec<Cand>, need: &Need) -> Option<Box<Found>> {
    for cand in cands {
        if browse::check_url(&cand.pl.url, cand.pl.source, ctx.p.allow_loopback).is_err()
            || need.replace.as_deref().is_some_and(|r| base_name(r) == cand.pl.name)
        {
            continue;
        }
        let obj = match browse::fetch(&cand.pl, ctx.store_root, ctx.index, ctx.dl).await {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!("téléchargement de {} : {e}", cand.pl.name);
                continue;
            }
        };
        let Some(meta) = jar_meta(&ctx.store_root.join(&obj.rel_path)) else { continue };
        if !compat_ok(&meta, ctx.mc, ctx.loader_s) || !meta_satisfies(&meta, ctx.loader_s, need) {
            continue;
        }
        if need.reqs.is_empty() && mod_check::selected(&meta, ctx.loader_s).is_empty() {
            continue;
        }
        if ctx.breaks_pack(&cand.pl.name, &meta, need.replace.as_deref()) {
            tracing::debug!("{} écarté : il créerait un nouveau problème dans le pack", cand.pl.name);
            continue;
        }
        return Some(Box::new(Found { cand, obj, meta }));
    }
    None
}

pub(super) async fn in_project(ctx: &Ctx<'_>, src: BrowseSource, project: &str, need: &Need) -> Outcome {
    match src {
        BrowseSource::Modrinth => {
            if browse::safe_token(project, "projet").is_err() {
                return Outcome::Nothing;
            }
            let c = mr_cands(ctx, project, need.tries()).await;
            try_cands(ctx, c, need).await.map_or(Outcome::Nothing, Outcome::Found)
        }
        BrowseSource::Curseforge => {
            let Ok(id) = project.parse::<u64>() else { return Outcome::Nothing };
            let (c, closed) = cf_cands(ctx, id, need.tries()).await;
            if let Some(f) = try_cands(ctx, c, need).await {
                return Outcome::Found(f);
            }
            if closed {
                let url = ctx
                    .p
                    .cf
                    .mod_info(id)
                    .await
                    .ok()
                    .and_then(|m| m.links.and_then(|l| l.website_url))
                    .filter(|u| u.starts_with("https://"));
                return Outcome::Closed(url);
            }
            Outcome::Nothing
        }
    }
}

/// Projets de dépendances déclarés : ceux dont le slug ressemble à `slug` d'abord, puis (sans slug trouvé) quelques autres.
pub(super) async fn by_hints(ctx: &Ctx<'_>, src: BrowseSource, hints: &Hints, slug: &str, need: &Need) -> Outcome {
    let want = norm_slug(slug);
    let mut known: Vec<(String, String)> = Vec::new(); // (identifiant du projet, slug)
    match src {
        BrowseSource::Modrinth => {
            for (pid, vid) in hints.mr_deps.iter().take(MAX_HINTS) {
                let pid = match (pid, vid) {
                    (Some(p), _) => p.clone(),
                    (None, Some(v)) if browse::safe_token(v, "version").is_ok() => {
                        match ctx.p.modrinth.version(v).await {
                            Ok(v) => v.project_id,
                            Err(_) => continue,
                        }
                    }
                    _ => continue,
                };
                if browse::safe_token(&pid, "projet").is_err() {
                    continue;
                }
                let s = ctx.p.modrinth.project(&pid).await.map(|p| p.slug).unwrap_or_default();
                known.push((pid, s));
            }
        }
        BrowseSource::Curseforge => {
            for id in hints.cf_deps.iter().take(MAX_HINTS) {
                let s = ctx.p.cf.mod_info(*id).await.map(|m| m.slug).unwrap_or_default();
                known.push((id.to_string(), s));
            }
        }
    }
    let (exact, others): (Vec<_>, Vec<_>) = known.into_iter().partition(|(_, s)| norm_slug(s) == want);
    let order: Vec<String> = if exact.is_empty() {
        others.into_iter().take(4).map(|(p, _)| p).collect()
    } else {
        exact.into_iter().map(|(p, _)| p).collect()
    };
    let mut closed = None;
    for pid in order {
        match in_project(ctx, src, &pid, need).await {
            Outcome::Found(f) => return Outcome::Found(f),
            Outcome::Closed(u) => closed = Some(u),
            Outcome::Nothing => {}
        }
    }
    closed.map_or(Outcome::Nothing, Outcome::Closed)
}

/// Repli : le slug du projet est souvent l'identifiant du mod.
pub(super) async fn by_slug(ctx: &Ctx<'_>, src: BrowseSource, slug: &str, need: &Need) -> Outcome {
    let want = norm_slug(slug);
    if want.is_empty() {
        return Outcome::Nothing;
    }
    match src {
        BrowseSource::Modrinth => {
            let mut tried = Vec::new();
            for s in [slug.to_string(), want.clone()] {
                if tried.contains(&s) {
                    continue;
                }
                tried.push(s.clone());
                if let Outcome::Found(f) = in_project(ctx, src, &s, need).await {
                    return Outcome::Found(f);
                }
            }
            Outcome::Nothing
        }
        BrowseSource::Curseforge => {
            if !ctx.p.cf.has_key() {
                return Outcome::Nothing;
            }
            let Ok(r) =
                ctx.p.cf.search(cfapi::CLASS_MOD, slug, Some(ctx.mc), None, cfapi::sort_field(None), 0, 5).await
            else {
                return Outcome::Nothing;
            };
            let mut closed = None;
            for hit in r.data.into_iter().filter(|m| norm_slug(&m.slug) == want) {
                match in_project(ctx, src, &hit.id.to_string(), need).await {
                    Outcome::Found(f) => return Outcome::Found(f),
                    Outcome::Closed(u) => closed = Some(u),
                    Outcome::Nothing => {}
                }
            }
            closed.map_or(Outcome::Nothing, Outcome::Closed)
        }
    }
}

pub(super) fn other(s: BrowseSource) -> BrowseSource {
    match s {
        BrowseSource::Modrinth => BrowseSource::Curseforge,
        BrowseSource::Curseforge => BrowseSource::Modrinth,
    }
}

/// Dépendance absente (ou trop ancienne) : via les dépendances du mod qui la requiert, puis par slug.
pub(super) async fn resolve_dependency(ctx: &Ctx<'_>, need: &Need, hints: &Hints, slug: &str) -> Outcome {
    let first = hints.pref.unwrap_or(BrowseSource::Modrinth);
    let mut closed = None;
    for src in [first, other(first)] {
        for o in [by_hints(ctx, src, hints, slug, need).await, by_slug(ctx, src, slug, need).await] {
            match o {
                Outcome::Found(f) => return Outcome::Found(f),
                Outcome::Closed(u) => closed = Some(u),
                Outcome::Nothing => {}
            }
        }
    }
    closed.map_or(Outcome::Nothing, Outcome::Closed)
}

/// Mise à jour d'un jar identifié vers la dernière version compatible de son projet (puis, à défaut, par slug).
pub(super) async fn resolve_update(ctx: &Ctx<'_>, ident: &Ident, slug: &str, need: &Need) -> Outcome {
    let first = ident.preferred();
    let mut closed = None;
    for src in [first, other(first)] {
        let project = match src {
            BrowseSource::Modrinth => ident.mr_project.clone(),
            BrowseSource::Curseforge => ident.cf_mod.map(|n| n.to_string()),
        };
        let mut outs = Vec::new();
        if let Some(p) = project {
            outs.push(in_project(ctx, src, &p, need).await);
        }
        outs.push(by_slug(ctx, src, slug, need).await);
        for o in outs {
            match o {
                Outcome::Found(f) => return Outcome::Found(f),
                Outcome::Closed(u) => closed = Some(u),
                Outcome::Nothing => {}
            }
        }
    }
    closed.map_or(Outcome::Nothing, Outcome::Closed)
}
