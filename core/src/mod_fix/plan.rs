//! `plan` : prévisualise les corrections sans rien écrire dans l'instance.

use super::identify::{identify, Ctx, Hints};
use super::names::{loader_str, main_mod};
use super::need::{provided_versions, Need};
use super::resolve::{resolve_dependency, resolve_update, Outcome};
use super::stage::{failure_reason, find_disabled, install_deps, realign, requirers_text, stage_found, State};
use super::*;

/// Calcule le plan de correction. N'écrit rien dans `game_dir` (les candidats vont dans le magasin).
#[allow(clippy::too_many_arguments)]
pub async fn plan(
    p: &Providers,
    mc: &str,
    loader: Loader,
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
    progress: ProgressCb<'_>,
) -> Result<PreparedFix> {
    let fingerprint = mods_fingerprint(game_dir);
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
    let metas: HashMap<String, Arc<JarMeta>> = det.jars.iter().cloned().collect();
    let active: Index = mod_check::build_index(&det.jars);
    let entries = mods::list(game_dir)?;
    let mut st = State::default();

    let errors: Vec<&ModIssue> = det.check.issues.iter().filter(|i| i.severity == "error").collect();
    let mut dups: BTreeMap<String, Vec<&ModIssue>> = BTreeMap::new();
    let mut wrongs: BTreeMap<String, Vec<&ModIssue>> = BTreeMap::new();
    let mut absent: BTreeMap<String, Vec<(&ModIssue, &DepDetail)>> = BTreeMap::new();
    let mut outdated: BTreeMap<String, Vec<(&ModIssue, &DepDetail)>> = BTreeMap::new();
    for i in &errors {
        match i.kind.as_str() {
            "incompatible" => st.unresolve(
                &i.file,
                &i.mod_name,
                &i.message,
                "Incompatibilité : choisis toi-même le mod à désactiver.".into(),
                None,
            ),
            "duplicate" => dups.entry(i.related.clone().unwrap_or_default()).or_default().push(i),
            "wrong_minecraft" | "wrong_loader" => wrongs.entry(i.file.clone()).or_default().push(i),
            "missing_dep" => match det.details.get(&(i.file.clone(), i.message.clone())) {
                Some(d) => match &d.provider {
                    None => absent.entry(d.id.clone()).or_default().push((i, d)),
                    Some(pf) => outdated.entry(pf.clone()).or_default().push((i, d)),
                },
                None => st.unresolve(
                    &i.file,
                    &i.mod_name,
                    &i.message,
                    "Problème non corrigeable automatiquement.".into(),
                    None,
                ),
            },
            _ => {
                st.unresolve(&i.file, &i.mod_name, &i.message, "Problème non corrigeable automatiquement.".into(), None)
            }
        }
    }
    let total = (dups.len() + wrongs.len() + absent.len() + outdated.len()) as u32 + 1;
    let done = std::sync::atomic::AtomicU32::new(0);
    let tick = |label: &str| {
        let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        progress(n, total, label);
    };
    progress(0, total, "Analyse des mods");

    // 1) Doublons : désactiver les exemplaires les plus anciens, sans réseau.
    let mut disabled: HashSet<String> = HashSet::new();
    for (reference, issues) in &dups {
        let mut members: Vec<String> = vec![reference.clone()];
        members.extend(issues.iter().map(|i| i.file.clone()));
        members.dedup();
        let ver = |f: &str| metas.get(f).and_then(|m| main_mod(m, ctx.loader_s)).and_then(|m| m.2);
        let mut best = reference.clone();
        let mut decided = false;
        for f in &members {
            if let (Some(a), Some(b)) = (ver(f), ver(&best)) {
                match vr::compare(&a, &b) {
                    Some(std::cmp::Ordering::Greater) => {
                        best = f.clone();
                        decided = true;
                    }
                    Some(std::cmp::Ordering::Less) => decided = true,
                    _ => {}
                }
            }
        }
        let issue_files: Vec<String> = issues.iter().map(|i| i.file.clone()).collect();
        for f in members.iter().filter(|f| **f != best) {
            let name = issues
                .iter()
                .find(|i| i.file == *f)
                .map(|i| i.mod_name.clone())
                .or_else(|| metas.get(f).and_then(|m| main_mod(m, ctx.loader_s)).map(|m| m.1))
                .unwrap_or_else(|| f.clone());
            let title = if decided {
                format!("Désactiver l'ancien exemplaire de {name}")
            } else {
                format!("Désactiver le doublon de {name}")
            };
            let action = FixAction {
                id: String::new(),
                kind: "disable".into(),
                title,
                detail: Some(format!("Garde {best}.")),
                source: None,
                file: Some(f.clone()),
                issue_files: issue_files.clone(),
            };
            st.push(action, Op::Disable(f.clone()));
            disabled.insert(f.clone());
        }
        tick("Doublons");
    }

    // 2) Dépendances absentes : réactiver d'abord un jar désactivé qui les fournit (hors ligne).
    let mut net_absent: Vec<(String, Vec<(&ModIssue, &DepDetail)>)> = Vec::new();
    for (id, items) in absent {
        let items: Vec<(&ModIssue, &DepDetail)> =
            items.into_iter().filter(|(i, _)| !disabled.contains(&i.file)).collect();
        if items.is_empty() {
            continue;
        }
        let need =
            Need::reqs(vec![(id.clone(), items.iter().map(|(_, d)| d.range.clone()).collect(), items[0].1.flavor)]);
        let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
        if let Some((base, name)) = find_disabled(&ctx, &entries, &need) {
            if let Some(i) = st.steps.iter().position(|s| matches!(&s.op, Op::Enable(f) if *f == base)) {
                st.add_issue_files(i, &issue_files);
            } else {
                let action = FixAction {
                    id: String::new(),
                    kind: "enable".into(),
                    title: format!("Réactiver {name}"),
                    detail: Some(format!("Requis par {}.", requirers_text(&items))),
                    source: None,
                    file: Some(base.clone()),
                    issue_files,
                };
                st.push(action, Op::Enable(base));
            }
            tick("Réactivation");
        } else {
            net_absent.push((id, items));
        }
    }

    // 3) Identification (un seul lot Modrinth, un seul lot CurseForge) des jars concernés.
    let mut to_identify: Vec<String> = Vec::new();
    for f in wrongs.keys() {
        to_identify.push(f.clone());
    }
    for (pf, items) in &outdated {
        if items.iter().any(|(i, _)| !disabled.contains(&i.file)) {
            to_identify.push(pf.clone());
            to_identify.extend(items.iter().map(|(i, _)| i.file.clone()));
        }
    }
    for (_, items) in &net_absent {
        for (i, _) in items {
            to_identify.push(i.file.clone());
        }
    }
    to_identify.sort();
    to_identify.dedup();
    to_identify.retain(|f| metas.contains_key(f));
    progress(done.load(std::sync::atomic::Ordering::Relaxed), total, "Identification des mods concernés");
    let idents = identify(&ctx, &to_identify).await;
    let ident_of = |f: &str| idents.get(f).cloned().unwrap_or_default();

    // 4) Mauvais Minecraft / loader : mise à jour du jar.
    let mut replaced: HashSet<String> = HashSet::new();
    for (file, issues) in &wrongs {
        let Some(meta) = metas.get(file) else { continue };
        let (mid, name, _) = main_mod(meta, ctx.loader_s).unwrap_or_else(|| (file.clone(), file.clone(), None));
        progress(done.load(std::sync::atomic::Ordering::Relaxed), total, &format!("Recherche d'une version de {name}"));
        let o =
            resolve_update(&ctx, &ident_of(file), &mid, &Need { replace: Some(file.clone()), ..Default::default() })
                .await;
        match o {
            Outcome::Found(f) => {
                let issue_files = vec![file.clone()];
                stage_found(
                    &ctx,
                    &mut st,
                    &f,
                    "update",
                    Some(file),
                    &issue_files,
                    Some(issues[0].message.clone()),
                    Some(&name),
                );
                replaced.insert(file.clone());
                install_deps(&ctx, &mut st, &active, &f, name.clone(), issue_files, 0).await;
            }
            o => {
                let (reason, url) = failure_reason(&ctx, &o);
                for i in issues {
                    st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                }
            }
        }
        tick(&name);
    }

    // 5) Fournisseur trop ancien : mise à jour du fournisseur.
    for (provider, items) in &outdated {
        let items: Vec<(&ModIssue, &DepDetail)> =
            items.iter().copied().filter(|(i, _)| !disabled.contains(&i.file) && !replaced.contains(&i.file)).collect();
        if items.is_empty() {
            continue;
        }
        let mut reqs: Vec<(String, Vec<String>, Flavor)> = Vec::new();
        for (_, d) in &items {
            match reqs.iter_mut().find(|r| r.0 == d.id) {
                Some(r) => r.1.push(d.range.clone()),
                None => reqs.push((d.id.clone(), vec![d.range.clone()], d.flavor)),
            }
        }
        let need = Need { reqs, replace: Some(provider.clone()), ..Default::default() };
        let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
        if let Some(idx) = st.covering(&need) {
            for i in idx {
                st.add_issue_files(i, &issue_files);
            }
            continue;
        }
        let Some(meta) = metas.get(provider) else {
            continue;
        };
        let (mid, name, _) = main_mod(meta, ctx.loader_s).unwrap_or_else(|| (provider.clone(), provider.clone(), None));
        progress(done.load(std::sync::atomic::Ordering::Relaxed), total, &format!("Recherche d'une version de {name}"));
        let o = resolve_update(&ctx, &ident_of(provider), &mid, &need).await;
        match o {
            Outcome::Found(f) => {
                let detail = format!("Requis par {}.", requirers_text(&items));
                stage_found(&ctx, &mut st, &f, "update", Some(provider), &issue_files, Some(detail), Some(&name));
                replaced.insert(provider.clone());
                install_deps(&ctx, &mut st, &active, &f, name.clone(), issue_files, 0).await;
            }
            o => {
                // Pas de version du fournisseur qui convienne : on prend l'autre côté, une version de chaque mod
                // qui l'exige qui accepte le fournisseur installé.
                let have = |d: &DepDetail| provided_versions(meta, ctx.loader_s, &d.id).into_iter().flatten().next();
                let rest =
                    realign(&ctx, &mut st, &active, &metas, &ident_of, &items, &have, &name, &mut replaced).await;
                let (reason, url) = failure_reason(&ctx, &o);
                for (i, _) in rest {
                    st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                }
            }
        }
        tick(&name);
    }

    // 6) Dépendances absentes : installation.
    for (id, items) in net_absent {
        let items: Vec<(&ModIssue, &DepDetail)> =
            items.into_iter().filter(|(i, _)| !disabled.contains(&i.file) && !replaced.contains(&i.file)).collect();
        if items.is_empty() {
            continue;
        }
        let need =
            Need::reqs(vec![(id.clone(), items.iter().map(|(_, d)| d.range.clone()).collect(), items[0].1.flavor)]);
        let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
        if let Some(idx) = st.covering(&need) {
            for i in idx {
                st.add_issue_files(i, &issue_files);
            }
            continue;
        }
        if st.installs >= MAX_INSTALLS {
            for (i, _) in &items {
                st.unresolve(
                    &i.file,
                    &i.mod_name,
                    &i.message,
                    "Trop de fichiers à installer en une fois : relance la correction ensuite.".into(),
                    None,
                );
            }
            continue;
        }
        let mut hints = Hints::default();
        for (i, _) in &items {
            let h = ident_of(&i.file).hints;
            hints.pref = hints.pref.or(h.pref);
            hints.mr_deps.extend(h.mr_deps);
            hints.cf_deps.extend(h.cf_deps);
        }
        progress(done.load(std::sync::atomic::Ordering::Relaxed), total, &format!("Recherche de {id}"));
        let o = resolve_dependency(&ctx, &need, &hints, &id).await;
        match o {
            Outcome::Found(f) => {
                let detail = format!("Requis par {}.", requirers_text(&items));
                stage_found(&ctx, &mut st, &f, "install", None, &issue_files, Some(detail), None);
                install_deps(&ctx, &mut st, &active, &f, id.clone(), issue_files, 0).await;
            }
            o => {
                let rest = realign(
                    &ctx,
                    &mut st,
                    &active,
                    &metas,
                    &ident_of,
                    &items,
                    &|_: &DepDetail| None,
                    &id,
                    &mut replaced,
                )
                .await;
                let (reason, url) = failure_reason(&ctx, &o);
                for (i, _) in rest {
                    st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                }
            }
        }
        tick(&id);
    }
    progress(total, total, "Terminé");

    // Ordre d'application : activer / désactiver d'abord, puis installer / mettre à jour (les identifiants restent stables).
    let steps = st.steps;
    let actions: Vec<FixAction> = steps.iter().map(|s| s.action.clone()).collect();
    Ok(PreparedFix { plan: FixPlan { plan_id: String::new(), actions, unresolved: st.unresolved }, fingerprint, steps })
}
