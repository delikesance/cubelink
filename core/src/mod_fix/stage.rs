//! État de la préparation d'un correctif : jars placés dans le magasin, dépendances, réalignement.

use super::identify::{Ctx, Ident};
use super::names::{base_name, clean_version, join_names, main_mod, source_label};
use super::need::{compat_ok, meta_satisfies, provided_versions, version_ok, Need};
use super::resolve::{resolve_dependency, resolve_update, Found, Outcome};
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub(super) steps: Vec<Step>,
    pub(super) unresolved: Vec<FixUnresolved>,
    /// Ids fournis par les installations / mises à jour prévues : (id, version, index du pas).
    pub(super) provided: Vec<(String, Option<String>, usize)>,
    pub(super) installs: usize,
}

impl State {
    pub(super) fn add_issue_files(&mut self, idx: usize, files: &[String]) {
        for f in files {
            if !self.steps[idx].action.issue_files.contains(f) {
                self.steps[idx].action.issue_files.push(f.clone());
            }
        }
    }

    /// Pas déjà prévus qui couvrent tous les besoins (alors on les réutilise).
    pub(super) fn covering(&self, need: &Need) -> Option<Vec<usize>> {
        let mut out = Vec::new();
        for (id, ranges, flavor) in &need.reqs {
            let hit =
                self.provided.iter().find(|(pid, v, _)| pid == id && version_ok(ranges, *flavor, v.as_deref()))?;
            if !out.contains(&hit.2) {
                out.push(hit.2);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    pub(super) fn push(&mut self, mut action: FixAction, op: Op) -> usize {
        action.id = format!("a{}", self.steps.len() + 1);
        self.steps.push(Step { action, op });
        self.steps.len() - 1
    }

    pub(super) fn unresolve(
        &mut self,
        file: &str,
        mod_name: &str,
        message: &str,
        reason: String,
        page_url: Option<String>,
    ) {
        let u = FixUnresolved {
            file: file.to_string(),
            mod_name: mod_name.to_string(),
            message: message.to_string(),
            reason,
            page_url,
        };
        if !self.unresolved.contains(&u) {
            self.unresolved.push(u);
        }
    }
}

pub(super) fn no_version_reason(ctx: &Ctx<'_>) -> String {
    let l = browse::accepted(ctx.loader_opt()).join("/");
    format!(
        "Aucune version compatible avec Minecraft {} ({}) sur Modrinth ni CurseForge.",
        ctx.mc,
        if l.is_empty() { "tout loader" } else { &l }
    )
}

pub(super) fn failure_reason(ctx: &Ctx<'_>, o: &Outcome) -> (String, Option<String>) {
    match o {
        Outcome::Closed(u) => {
            ("L'auteur interdit le téléchargement par les applications (CurseForge).".into(), u.clone())
        }
        _ => (no_version_reason(ctx), None),
    }
}

/// Enregistre une installation ou une mise à jour trouvée.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_found(
    ctx: &Ctx<'_>,
    st: &mut State,
    f: &Found,
    kind: &str,
    file: Option<&str>,
    issue_files: &[String],
    detail: Option<String>,
    old_name: Option<&str>,
) -> usize {
    // Même fichier déjà prévu : on réutilise.
    if let Some(i) = st.steps.iter().position(|s| matches!(&s.op, Op::Install { pl, .. } if pl.name == f.cand.pl.name))
    {
        st.add_issue_files(i, issue_files);
        return i;
    }
    let (id, name, ver) =
        main_mod(&f.meta, ctx.loader_s).unwrap_or_else(|| (f.cand.pl.name.clone(), f.cand.pl.name.clone(), None));
    let _ = id;
    let version = clean_version(ver.as_deref()).unwrap_or_else(|| f.cand.version.clone());
    let src = source_label(f.cand.pl.source);
    let title = if kind == "update" {
        format!("Mettre à jour {} vers {version} ({src})", old_name.unwrap_or(&name))
    } else {
        format!("Installer {name} {version} ({src})")
    };
    let replace: Vec<String> = file.map(|f| vec![f.to_string()]).unwrap_or_default();
    let action = FixAction {
        id: String::new(),
        kind: kind.into(),
        title,
        detail,
        source: Some(f.cand.pl.source.as_str().to_string()),
        file: file.map(str::to_string),
        issue_files: issue_files.to_vec(),
    };
    let idx = st.push(action, Op::Install { pl: Box::new(f.cand.pl.clone()), obj: f.obj.clone(), replace });
    st.installs += 1;
    for m in mod_check::selected(&f.meta, ctx.loader_s) {
        st.provided.push((m.id.clone(), m.version.clone(), idx));
        for (p, pv) in &m.provides {
            st.provided.push((p.clone(), pv.clone().or_else(|| m.version.clone()), idx));
        }
    }
    for (n, v) in &f.meta.nested {
        st.provided.push((n.clone(), v.clone(), idx));
    }
    idx
}

/// Dépendances obligatoires du jar qu'aucun jar actif, aucune autre action ni lui-même ne fournit.
pub(super) fn unmet_deps(
    ctx: &Ctx<'_>,
    st: &State,
    active: &Index,
    meta: &JarMeta,
) -> Vec<(String, Vec<String>, Flavor)> {
    let mixinextras_builtin = ctx.loader_s != "forge"
        && (ctx.loader_s != "neoforge" || vr::compare(ctx.mc, "1.20.4").is_some_and(|o| o != std::cmp::Ordering::Less));
    let mut out: Vec<(String, Vec<String>, Flavor)> = Vec::new();
    for m in mod_check::selected(meta, ctx.loader_s) {
        for d in &m.deps {
            if d.kind != DepKind::Required
                || d.side == "SERVER"
                || d.id == "minecraft"
                || mod_check::BUILTIN_IDS.contains(&d.id.as_str())
                || (d.id == "mixinextras" && mixinextras_builtin)
            {
                continue;
            }
            let ranges = vec![d.range.clone()];
            let flavor = m.flavor();
            let by_active = active
                .get(&d.id)
                .is_some_and(|ps| ps.iter().any(|p| version_ok(&ranges, flavor, p.version.as_deref())));
            let by_plan = st.provided.iter().any(|(id, v, _)| *id == d.id && version_ok(&ranges, flavor, v.as_deref()));
            let by_self =
                provided_versions(meta, ctx.loader_s, &d.id).iter().any(|v| version_ok(&ranges, flavor, v.as_deref()));
            if !(by_active || by_plan || by_self) && !out.iter().any(|(i, _, _)| *i == d.id) {
                out.push((d.id.clone(), ranges, flavor));
            }
        }
    }
    out
}

/// Installe les dépendances obligatoires du candidat retenu (profondeur bornée).
pub(super) fn install_deps<'a>(
    ctx: &'a Ctx<'a>,
    st: &'a mut State,
    active: &'a Index,
    parent: &'a Found,
    parent_title: String,
    issue_files: Vec<String>,
    depth: u32,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if depth >= MAX_DEPTH {
            return;
        }
        let deps = unmet_deps(ctx, st, active, &parent.meta);
        let pname = main_mod(&parent.meta, ctx.loader_s).map_or(parent.cand.pl.name.clone(), |m| m.1);
        for (id, ranges, flavor) in deps {
            if st.installs >= MAX_INSTALLS {
                return;
            }
            let need = Need::reqs(vec![(id.clone(), ranges, flavor)]);
            if let Some(idx) = st.covering(&need) {
                for i in idx {
                    st.add_issue_files(i, &issue_files);
                }
                continue;
            }
            match resolve_dependency(ctx, &need, &parent.cand.hints, &id).await {
                Outcome::Found(f) => {
                    stage_found(ctx, st, &f, "install", None, &issue_files, Some(format!("Requis par {pname}.")), None);
                    install_deps(ctx, st, active, &f, parent_title.clone(), issue_files.clone(), depth + 1).await;
                }
                o => {
                    let (reason, url) = failure_reason(ctx, &o);
                    let file = issue_files.first().cloned().unwrap_or_default();
                    st.unresolve(&file, &pname, &format!("Requiert {id} (absent)."), reason, url);
                }
            }
        }
    })
}

/// Un jar désactivé qui fournit les ids manquants.
pub(super) fn find_disabled(ctx: &Ctx<'_>, entries: &[mods::ModEntry], need: &Need) -> Option<(String, String)> {
    let dir = ctx.mods_dir();
    for e in entries.iter().filter(|e| !e.enabled) {
        let Some(meta) = jar_meta(&dir.join(&e.file)) else { continue };
        if meta_satisfies(&meta, ctx.loader_s, need) && compat_ok(&meta, ctx.mc, ctx.loader_s) {
            let base = base_name(&e.file).to_string();
            let name = main_mod(&meta, ctx.loader_s).map_or(base.clone(), |m| m.1);
            return Some((base, name));
        }
    }
    None
}

pub(super) fn requirers_text(items: &[(&ModIssue, &DepDetail)]) -> String {
    let names: Vec<String> = items.iter().map(|(i, _)| i.mod_name.clone()).collect();
    join_names(&names)
}

/// Change de version chaque mod qui exige une dépendance introuvable ou trop récente : la plus récente compatible
/// avec ce Minecraft / loader qui accepte la dépendance telle qu'installée (`have` : `None` = ne pas l'exiger).
/// Renvoie les problèmes restés sans solution.
#[allow(clippy::too_many_arguments)]
pub(super) async fn realign<'i>(
    ctx: &Ctx<'_>,
    st: &mut State,
    active: &Index,
    metas: &HashMap<String, Arc<JarMeta>>,
    ident_of: &(dyn Fn(&str) -> Ident + Sync),
    items: &[(&'i ModIssue, &'i DepDetail)],
    have: &(dyn Fn(&DepDetail) -> Option<String> + Sync),
    dep_label: &str,
    replaced: &mut HashSet<String>,
) -> Vec<(&'i ModIssue, &'i DepDetail)> {
    let mut rest = Vec::new();
    for (i, d) in items.iter().copied() {
        if replaced.contains(&i.file) || st.installs >= MAX_INSTALLS {
            rest.push((i, d));
            continue;
        }
        let Some(meta) = metas.get(&i.file) else {
            rest.push((i, d));
            continue;
        };
        let Some((mid, name, old_ver)) = main_mod(meta, ctx.loader_s) else {
            rest.push((i, d));
            continue;
        };
        let have_v = have(d);
        let need = Need {
            reqs: vec![(mid.clone(), Vec::new(), d.flavor)],
            accept: vec![(d.id.clone(), have_v.clone())],
            replace: Some(i.file.clone()),
        };
        match resolve_update(ctx, &ident_of(&i.file), &mid, &need).await {
            Outcome::Found(f) => {
                let issue_files = vec![i.file.clone()];
                let detail = match &have_v {
                    Some(v) => format!("Accepte {dep_label} {} déjà installé : aucun {dep_label} plus récent n'existe pour Minecraft {}.", clean_version(Some(v)).unwrap_or_else(|| v.clone()), ctx.mc),
                    None => format!("N'a plus besoin de {dep_label}, introuvable pour Minecraft {}.", ctx.mc),
                };
                let idx = stage_found(ctx, st, &f, "update", Some(&i.file), &issue_files, Some(detail), Some(&name));
                let new_ver = main_mod(&f.meta, ctx.loader_s)
                    .and_then(|m| clean_version(m.2.as_deref()))
                    .unwrap_or_else(|| f.cand.version.clone());
                let older = old_ver.as_deref().and_then(|o| vr::compare(&new_ver, o)) == Some(std::cmp::Ordering::Less);
                if older {
                    st.steps[idx].action.title =
                        format!("Revenir à {name} {new_ver} ({})", source_label(f.cand.pl.source));
                }
                replaced.insert(i.file.clone());
                install_deps(ctx, st, active, &f, name.clone(), issue_files, 0).await;
            }
            _ => rest.push((i, d)),
        }
    }
    rest
}
