//! Vérification de la compatibilité d'un contenu avant son ajout.

use super::backup::same_mod_files;
use super::identify::{cf_hints, mr_hints, Ctx};
use super::names::{base_name, invalid, loader_str};
use super::resolve::Cand;
use super::*;

/// Verdict pour une version d'un projet dans une instance.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct VersionVerdict {
    pub version_id: String,
    pub ok: bool,
    /// Problèmes que cette version créerait (« Iris : Requiert Sodium 0.9.x… »).
    pub problems: Vec<String>,
}

/// Résultat de [`check_content`].
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, specta::Type)]
pub struct ContentCheck {
    /// Fichiers de l'instance qui sont déjà ce projet (nom activé, même s'ils sont désactivés).
    pub installed: Vec<String>,
    /// Version la plus récente qui n'ajoute aucun problème au pack.
    pub recommended: Option<String>,
    pub verdicts: Vec<VersionVerdict>,
    /// Mods déjà présents qui empêchent toute version testée (noms affichables).
    pub blockers: Vec<String>,
}

/// Versions essayées pour trouver la version recommandée.
pub(super) const CONTENT_TRIES: usize = 8;

/// Versions compatibles Minecraft / loader, la plus récente d'abord : (id de version, candidat ou raison).
async fn version_candidates(
    p: &Providers,
    ctx: &Ctx<'_>,
    source: BrowseSource,
    project: &str,
) -> Result<Vec<(String, std::result::Result<Cand, String>)>> {
    let mc = ctx.mc;
    let mut cands: Vec<(String, std::result::Result<Cand, String>)> = Vec::new();
    match source {
        BrowseSource::Modrinth => {
            for v in browse::modrinth_versions(p, project, BrowseKind::Mod, Some(mc), ctx.loader_opt()).await? {
                let c = browse::plan_modrinth(p, &v, ".jar")
                    .map(|pl| Cand { pl, version: v.version_number.clone(), hints: mr_hints(&v) })
                    .map_err(|e| e.to_string());
                cands.push((v.id.clone(), c));
            }
        }
        BrowseSource::Curseforge => {
            let id: u64 = project.parse().map_err(|_| invalid("identifiant CurseForge invalide"))?;
            for f in browse::cf_versions(p, project, BrowseKind::Mod, Some(mc), ctx.loader_opt()).await? {
                let c = browse::plan_cf(p, &f, id, ".jar")
                    .map(|pl| Cand { pl, version: f.display_name.clone(), hints: cf_hints(&f) })
                    .map_err(|_| "L'auteur interdit le téléchargement par les applications.".to_string());
                cands.push((f.id.to_string(), c));
            }
        }
    }
    Ok(cands)
}

/// Essaie les versions d'un mod dans le pack (simulation, rien n'est écrit dans l'instance) : version recommandée,
/// verdict par version, fichiers déjà installés. `only` : ne juger que cette version.
#[allow(clippy::too_many_arguments)]
pub async fn check_content(
    p: &Providers,
    mc: &str,
    loader: Loader,
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
    source: BrowseSource,
    project: &str,
    only: Option<&str>,
) -> Result<ContentCheck> {
    let det = mod_check::check_detailed(game_dir, mc, loader_str(loader))?;
    let baseline = det
        .check
        .issues
        .iter()
        .filter(|i| i.severity == "error")
        .map(|i| (i.file.clone(), i.message.clone()))
        .collect();
    let ctx =
        Ctx { p, mc, loader, loader_s: loader_str(loader), game_dir, store_root, index, dl, jars: &det.jars, baseline };
    let entries = mods::list(game_dir)?;
    let mut out = ContentCheck::default();

    // Déjà installé d'après la provenance.
    for (file, pr) in mods::read_provenance(game_dir) {
        if pr.source == source.as_str()
            && pr.id == project
            && entries.iter().any(|e| base_name(&e.file) == file)
            && !out.installed.contains(&file)
        {
            out.installed.push(file);
        }
    }

    let mut cands = version_candidates(p, &ctx, source, project).await?;
    if let Some(o) = only {
        cands.retain(|(id, _)| id == o);
    }

    let dir = ctx.mods_dir();
    let mut first_problems: Option<Vec<ModIssue>> = None;
    for (vid, cand) in cands.into_iter().take(if only.is_some() { 1 } else { CONTENT_TRIES }) {
        let cand = match cand {
            Ok(c) => c,
            Err(reason) => {
                out.verdicts.push(VersionVerdict { version_id: vid, ok: false, problems: vec![reason] });
                continue;
            }
        };
        if browse::check_url(&cand.pl.url, cand.pl.source, p.allow_loopback).is_err() {
            continue;
        }
        let obj = match browse::fetch(&cand.pl, store_root, index, dl).await {
            Ok(o) => o,
            Err(e) => {
                out.verdicts.push(VersionVerdict {
                    version_id: vid,
                    ok: false,
                    problems: vec![format!("Téléchargement impossible : {e}")],
                });
                continue;
            }
        };
        let Some(meta) = jar_meta(&store_root.join(&obj.rel_path)) else { continue };
        // Le même mod déjà présent (activé ou non) : il serait remplacé, donc on le retire de la simulation.
        let mut same: Vec<String> = Vec::new();
        for e in same_mod_files(&entries, &dir, &det.jars, &meta, ctx.loader_s) {
            let b = base_name(&e).to_string();
            if !same.contains(&b) {
                same.push(b);
            }
        }
        for f in &same {
            if !out.installed.contains(f) {
                out.installed.push(f.clone());
            }
        }
        let replace: Vec<&str> = same.iter().map(String::as_str).collect();
        let issues = ctx.new_issues(&cand.pl.name, &meta, &replace);
        let ok = issues.is_empty();
        out.verdicts.push(VersionVerdict {
            version_id: vid.clone(),
            ok,
            problems: issues.iter().map(|i| format!("{} : {}", i.mod_name, i.message)).collect(),
        });
        if ok {
            out.recommended = Some(vid);
            break;
        }
        if first_problems.is_none() {
            first_problems = Some(issues);
        }
    }
    if out.recommended.is_none() {
        // Ce qui bloque toutes les versions essayées (d'après la plus récente).
        for i in first_problems.unwrap_or_default() {
            let label = format!("{} : {}", i.mod_name, i.message);
            if !out.blockers.contains(&label) {
                out.blockers.push(label);
            }
        }
    }
    Ok(out)
}
