//! Étapes du plan qui interrogent le réseau : mises à jour de jars et installation des dépendances absentes.

use super::identify::Hints;
use super::names::main_mod;
use super::need::{provided_versions, Need};
use super::plan::{DepIssues, Issues, Run};
use super::resolve::{resolve_dependency, resolve_update, Outcome};
use super::stage::{failure_reason, install_deps, realign, requirers_text, stage_found};
use super::*;

impl Run<'_> {
    /// Mauvais Minecraft / loader : met à jour le jar.
    pub(super) async fn update_wrong_versions(&mut self, wrongs: &BTreeMap<String, Issues<'_>>) {
        let idents = &self.idents;
        let ident_of = |f: &str| idents.get(f).cloned().unwrap_or_default();
        // 4) Mauvais Minecraft / loader : mise à jour du jar.
        for (file, issues) in wrongs {
            let Some(meta) = self.metas.get(file) else { continue };
            let (mid, name, _) =
                main_mod(meta, self.ctx.loader_s).unwrap_or_else(|| (file.clone(), file.clone(), None));
            self.progress.say(&format!("Recherche d'une version de {name}"));
            let o = resolve_update(
                &self.ctx,
                &ident_of(file),
                &mid,
                &Need { replace: Some(file.clone()), ..Default::default() },
            )
            .await;
            match o {
                Outcome::Found(f) => {
                    let issue_files = vec![file.clone()];
                    stage_found(
                        &self.ctx,
                        &mut self.st,
                        &f,
                        "update",
                        Some(file),
                        &issue_files,
                        Some(issues[0].message.clone()),
                        Some(&name),
                    );
                    self.replaced.insert(file.clone());
                    install_deps(&self.ctx, &mut self.st, &self.active, &f, name.clone(), issue_files, 0).await;
                }
                o => {
                    let (reason, url) = failure_reason(&self.ctx, &o);
                    for i in issues {
                        self.st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                    }
                }
            }
            self.progress.tick(&name);
        }
    }

    /// Fournisseur trop ancien : met à jour le fournisseur, sinon réaligne les mods qui l'exigent.
    pub(super) async fn update_providers(&mut self, outdated: &BTreeMap<String, DepIssues<'_>>) {
        let idents = &self.idents;
        let ident_of = |f: &str| idents.get(f).cloned().unwrap_or_default();
        // 5) Fournisseur trop ancien : mise à jour du fournisseur.
        for (provider, items) in outdated {
            let items: Vec<(&ModIssue, &DepDetail)> = items
                .iter()
                .copied()
                .filter(|(i, _)| !self.disabled.contains(&i.file) && !self.replaced.contains(&i.file))
                .collect();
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
            if let Some(idx) = self.st.covering(&need) {
                for i in idx {
                    self.st.add_issue_files(i, &issue_files);
                }
                continue;
            }
            let Some(meta) = self.metas.get(provider) else {
                continue;
            };
            let (mid, name, _) =
                main_mod(meta, self.ctx.loader_s).unwrap_or_else(|| (provider.clone(), provider.clone(), None));
            self.progress.say(&format!("Recherche d'une version de {name}"));
            let o = resolve_update(&self.ctx, &ident_of(provider), &mid, &need).await;
            match o {
                Outcome::Found(f) => {
                    let detail = format!("Requis par {}.", requirers_text(&items));
                    stage_found(
                        &self.ctx,
                        &mut self.st,
                        &f,
                        "update",
                        Some(provider),
                        &issue_files,
                        Some(detail),
                        Some(&name),
                    );
                    self.replaced.insert(provider.clone());
                    install_deps(&self.ctx, &mut self.st, &self.active, &f, name.clone(), issue_files, 0).await;
                }
                o => {
                    // Pas de version du fournisseur qui convienne : on prend l'autre côté, une version de chaque mod
                    // qui l'exige qui accepte le fournisseur installé.
                    let have =
                        |d: &DepDetail| provided_versions(meta, self.ctx.loader_s, &d.id).into_iter().flatten().next();
                    let rest = realign(
                        &self.ctx,
                        &mut self.st,
                        &self.active,
                        &self.metas,
                        &ident_of,
                        &items,
                        &have,
                        &name,
                        &mut self.replaced,
                    )
                    .await;
                    let (reason, url) = failure_reason(&self.ctx, &o);
                    for (i, _) in rest {
                        self.st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                    }
                }
            }
            self.progress.tick(&name);
        }
    }

    /// Dépendances absentes : les installe.
    pub(super) async fn install_absent(&mut self, net_absent: Vec<(String, DepIssues<'_>)>) {
        let idents = &self.idents;
        let ident_of = |f: &str| idents.get(f).cloned().unwrap_or_default();
        // 6) Dépendances absentes : installation.
        for (id, items) in net_absent {
            let items: Vec<(&ModIssue, &DepDetail)> = items
                .into_iter()
                .filter(|(i, _)| !self.disabled.contains(&i.file) && !self.replaced.contains(&i.file))
                .collect();
            if items.is_empty() {
                continue;
            }
            let need =
                Need::reqs(vec![(id.clone(), items.iter().map(|(_, d)| d.range.clone()).collect(), items[0].1.flavor)]);
            let issue_files: Vec<String> = items.iter().map(|(i, _)| i.file.clone()).collect();
            if let Some(idx) = self.st.covering(&need) {
                for i in idx {
                    self.st.add_issue_files(i, &issue_files);
                }
                continue;
            }
            if self.st.installs >= MAX_INSTALLS {
                for (i, _) in &items {
                    self.st.unresolve(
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
            self.progress.say(&format!("Recherche de {id}"));
            let o = resolve_dependency(&self.ctx, &need, &hints, &id).await;
            match o {
                Outcome::Found(f) => {
                    let detail = format!("Requis par {}.", requirers_text(&items));
                    stage_found(&self.ctx, &mut self.st, &f, "install", None, &issue_files, Some(detail), None);
                    install_deps(&self.ctx, &mut self.st, &self.active, &f, id.clone(), issue_files, 0).await;
                }
                o => {
                    let rest = realign(
                        &self.ctx,
                        &mut self.st,
                        &self.active,
                        &self.metas,
                        &ident_of,
                        &items,
                        &|_: &DepDetail| None,
                        &id,
                        &mut self.replaced,
                    )
                    .await;
                    let (reason, url) = failure_reason(&self.ctx, &o);
                    for (i, _) in rest {
                        self.st.unresolve(&i.file, &i.mod_name, &i.message, reason.clone(), url.clone());
                    }
                }
            }
            self.progress.tick(&id);
        }
    }
}
