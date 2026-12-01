//! `plan` : prévisualise les corrections sans rien écrire dans l'instance.

use super::identify::{identify, Ctx, Ident};
use super::names::{loader_str, main_mod};
use super::need::Need;
use super::stage::{find_disabled, requirers_text, State};
use super::*;
use crate::mod_check::Detailed;
use std::sync::atomic::{AtomicU32, Ordering};

pub(super) type Issues<'a> = Vec<&'a ModIssue>;
pub(super) type DepIssues<'a> = Vec<(&'a ModIssue, &'a DepDetail)>;

/// Erreurs du pack, regroupées par façon de les corriger.
struct Groups<'a> {
    dups: BTreeMap<String, Issues<'a>>,
    wrongs: BTreeMap<String, Issues<'a>>,
    absent: BTreeMap<String, DepIssues<'a>>,
    outdated: BTreeMap<String, DepIssues<'a>>,
}

/// Avancement : un pas par groupe d'erreurs traité.
pub(super) struct Progress<'a> {
    pub(super) cb: ProgressCb<'a>,
    pub(super) total: u32,
    pub(super) done: AtomicU32,
}

impl Progress<'_> {
    pub(super) fn tick(&self, label: &str) {
        let n = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        (self.cb)(n, self.total, label);
    }

    pub(super) fn say(&self, label: &str) {
        (self.cb)(self.done.load(Ordering::Relaxed), self.total, label);
    }
}

/// Ce que les étapes du plan partagent.
pub(super) struct Run<'a> {
    pub(super) ctx: Ctx<'a>,
    pub(super) metas: HashMap<String, Arc<JarMeta>>,
    pub(super) active: Index,
    pub(super) entries: Vec<mods::ModEntry>,
    pub(super) st: State,
    pub(super) disabled: HashSet<String>,
    pub(super) replaced: HashSet<String>,
    pub(super) idents: HashMap<String, Ident>,
    pub(super) progress: Progress<'a>,
}

/// Range chaque erreur du pack dans le groupe qui sait la corriger ; le reste est déclaré non résolu.
fn classify<'a>(det: &'a Detailed, st: &mut State) -> Groups<'a> {
    let mut g =
        Groups { dups: BTreeMap::new(), wrongs: BTreeMap::new(), absent: BTreeMap::new(), outdated: BTreeMap::new() };
    let errors = det.check.issues.iter().filter(|i| i.severity == "error");
    for i in errors {
        match i.kind.as_str() {
            "incompatible" => st.unresolve(
                &i.file,
                &i.mod_name,
                &i.message,
                "Incompatibilité : choisis toi-même le mod à désactiver.".into(),
                None,
            ),
            "duplicate" => g.dups.entry(i.related.clone().unwrap_or_default()).or_default().push(i),
            "wrong_minecraft" | "wrong_loader" => g.wrongs.entry(i.file.clone()).or_default().push(i),
            "missing_dep" => match det.details.get(&(i.file.clone(), i.message.clone())) {
                Some(d) => match &d.provider {
                    None => g.absent.entry(d.id.clone()).or_default().push((i, d)),
                    Some(pf) => g.outdated.entry(pf.clone()).or_default().push((i, d)),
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
    g
}

impl Run<'_> {
    /// Doublons : désactive les exemplaires les plus anciens, sans réseau.
    fn disable_duplicates(&mut self, dups: &BTreeMap<String, Issues<'_>>) {
        for (reference, issues) in dups {
            let mut members: Vec<String> = vec![reference.clone()];
            members.extend(issues.iter().map(|i| i.file.clone()));
            members.dedup();
            let ver = |f: &str| self.metas.get(f).and_then(|m| main_mod(m, self.ctx.loader_s)).and_then(|m| m.2);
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
                    .or_else(|| self.metas.get(f).and_then(|m| main_mod(m, self.ctx.loader_s)).map(|m| m.1))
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
                self.st.push(action, Op::Disable(f.clone()));
                self.disabled.insert(f.clone());
            }
            self.progress.tick("Doublons");
        }
    }

    /// Dépendances absentes : réactive d'abord un jar désactivé qui les fournit (hors ligne) ; le reste attend le réseau.
    fn reenable_or_defer<'i>(&mut self, absent: BTreeMap<String, DepIssues<'i>>) -> Vec<(String, DepIssues<'i>)> {
        // 2) Dépendances absentes : réactiver d'abord un jar désactivé qui les fournit (hors ligne).
        let mut net_absent: Vec<(String, Vec<(&ModIssue, &DepDetail)>)> = Vec::new();
        for (id, items) in absent {
            let items: Vec<(&ModIssue, &DepDetail)> =
                items.into_iter().filter(|(i, _)| !self.disabled.contains(&i.file)).collect();
            if items.is_empty() {
                continue;
            }
            let need =
                Need::reqs(vec![(id.clone(), items.iter().map(|(_, d)| d.range.clone()).collect(), items[0].1.flavor)]);
            let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
            if let Some((base, name)) = find_disabled(&self.ctx, &self.entries, &need) {
                if let Some(i) = self.st.steps.iter().position(|s| matches!(&s.op, Op::Enable(f) if *f == base)) {
                    self.st.add_issue_files(i, &issue_files);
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
                    self.st.push(action, Op::Enable(base));
                }
                self.progress.tick("Réactivation");
            } else {
                net_absent.push((id, items));
            }
        }

        net_absent
    }

    /// Identifie en un lot les jars concernés par les étapes suivantes.
    async fn identify_concerned(
        &mut self,
        wrongs: &BTreeMap<String, Issues<'_>>,
        outdated: &BTreeMap<String, DepIssues<'_>>,
        net_absent: &[(String, DepIssues<'_>)],
    ) {
        // 3) Identification (un seul lot Modrinth, un seul lot CurseForge) des jars concernés.
        let mut to_identify: Vec<String> = Vec::new();
        for f in wrongs.keys() {
            to_identify.push(f.clone());
        }
        for (pf, items) in outdated {
            if items.iter().any(|(i, _)| !self.disabled.contains(&i.file)) {
                to_identify.push(pf.clone());
                to_identify.extend(items.iter().map(|(i, _)| i.file.clone()));
            }
        }
        for (_, items) in net_absent {
            for (i, _) in items {
                to_identify.push(i.file.clone());
            }
        }
        to_identify.sort();
        to_identify.dedup();
        to_identify.retain(|f| self.metas.contains_key(f));
        self.progress.say("Identification des mods concernés");
        self.idents = identify(&self.ctx, &to_identify).await;
    }
}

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
    let mut st = State::default();
    let groups = classify(&det, &mut st);
    let total = (groups.dups.len() + groups.wrongs.len() + groups.absent.len() + groups.outdated.len()) as u32 + 1;
    let mut run = Run {
        ctx,
        metas: det.jars.iter().cloned().collect(),
        active: mod_check::build_index(&det.jars),
        entries: mods::list(game_dir)?,
        st,
        disabled: HashSet::new(),
        replaced: HashSet::new(),
        idents: HashMap::new(),
        progress: Progress { cb: progress, total, done: AtomicU32::new(0) },
    };
    run.progress.say("Analyse des mods");
    run.disable_duplicates(&groups.dups);
    let net_absent = run.reenable_or_defer(groups.absent);
    run.identify_concerned(&groups.wrongs, &groups.outdated, &net_absent).await;
    run.update_wrong_versions(&groups.wrongs).await;
    run.update_providers(&groups.outdated).await;
    run.install_absent(net_absent).await;
    (run.progress.cb)(total, total, "Terminé");

    // Ordre d'application : activer / désactiver d'abord, puis installer / mettre à jour (les identifiants restent stables).
    let steps = run.st.steps;
    let actions: Vec<FixAction> = steps.iter().map(|s| s.action.clone()).collect();
    Ok(PreparedFix {
        plan: FixPlan { plan_id: String::new(), actions, unresolved: run.st.unresolved },
        fingerprint,
        steps,
    })
}
