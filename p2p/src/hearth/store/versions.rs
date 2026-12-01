//! Ingestion des versions d'un groupe.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use super::{io_err, write_atomic, Group, StoreError};
use crate::hearth::model::GroupState;
use crate::hearth::version::{Inserted, SignedVersion, VersionError, VersionGraph, VersionId};

/// Résultat de [`Group::add_versions`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct VersionsReport {
    /// Versions nouvelles, dans l'ordre d'insertion.
    pub added: Vec<VersionId>,
    /// Versions déjà connues.
    pub known: usize,
    /// Versions refusées, avec la raison (affichable).
    pub rejected: Vec<(VersionId, String)>,
}

/// Insère `batch` dans `graph` : `strict` est l'état du groupe, `loose` celui qui admet aussi les anciens membres
/// (voir l'en-tête du module). Rend les versions réellement ajoutées (dans l'ordre) et le rapport.
pub(super) fn insert_batch(
    graph: &mut VersionGraph,
    strict: &GroupState,
    loose: &GroupState,
    batch: Vec<SignedVersion>,
) -> (Vec<SignedVersion>, VersionsReport) {
    let mut report = VersionsReport::default();
    let mut accepted: Vec<SignedVersion> = Vec::new();
    let mut pending = sort_pending(batch);
    let mut ex_member: BTreeSet<VersionId> = BTreeSet::new();
    loop {
        settle_strict(graph, strict, loose, &mut pending, &mut ex_member, &mut report, &mut accepted);
        if ex_member.is_empty() {
            break;
        }
        let endorsed = endorsed_ex_members(strict, &pending, &ex_member);
        let admitted =
            admit_endorsed(graph, loose, &mut pending, &mut ex_member, &endorsed, &mut report, &mut accepted);
        if !admitted {
            break;
        }
    }
    reject_leftovers(pending, &ex_member, &mut report);
    (accepted, report)
}

/// Dédoublonne et trie : les parents d'abord (numéro croissant).
pub(super) fn sort_pending(batch: Vec<SignedVersion>) -> Vec<(VersionId, SignedVersion)> {
    let mut pending: BTreeMap<VersionId, SignedVersion> = BTreeMap::new();
    for v in batch {
        pending.entry(v.id()).or_insert(v);
    }
    let mut order: Vec<VersionId> = pending.keys().copied().collect();
    order.sort_by_key(|id| (pending[id].header.number, *id));
    order.into_iter().filter_map(|id| pending.remove(&id).map(|v| (id, v))).collect()
}

/// Passes sur les versions en attente, jusqu'à ce qu'aucune n'avance.
fn settle_strict(
    graph: &mut VersionGraph,
    strict: &GroupState,
    loose: &GroupState,
    pending: &mut Vec<(VersionId, SignedVersion)>,
    ex_member: &mut BTreeSet<VersionId>,
    report: &mut VersionsReport,
    accepted: &mut Vec<SignedVersion>,
) {
    let mut progress = true;
    while progress {
        progress = false;
        let mut still = Vec::new();
        for (id, v) in std::mem::take(pending) {
            match graph.insert(strict, v.clone()) {
                Ok(Inserted::New) => {
                    report.added.push(id);
                    accepted.push(v);
                    progress = true;
                }
                Ok(Inserted::AlreadyKnown) => {
                    report.known += 1;
                    progress = true;
                }
                Err(VersionError::ParentUnknown(_)) => still.push((id, v)),
                Err(VersionError::NotMember) if loose.is_member(&v.header.author) => {
                    ex_member.insert(id);
                    still.push((id, v));
                }
                Err(e) => {
                    report.rejected.push((id, e.to_string()));
                    progress = true;
                }
            }
        }
        *pending = still;
    }
}

/// Versions d'anciens membres : admises si une version d'un membre actuel les a pour ancêtre.
fn endorsed_ex_members(
    strict: &GroupState,
    pending: &[(VersionId, SignedVersion)],
    ex_member: &BTreeSet<VersionId>,
) -> BTreeSet<VersionId> {
    let by_id: BTreeMap<VersionId, &SignedVersion> = pending.iter().map(|(id, v)| (*id, v)).collect();
    let mut endorsed: BTreeSet<VersionId> = BTreeSet::new();
    for (id, v) in pending {
        if ex_member.contains(id) || !strict.is_member(&v.header.author) || !v.verify() {
            continue;
        }
        let mut cur = v.header.parent;
        while let Some(p) = cur {
            if !by_id.contains_key(&p) || !endorsed.insert(p) {
                break;
            }
            cur = by_id[&p].header.parent;
        }
    }
    endorsed
}

/// Insère les versions d'anciens membres cautionnées ; rend `true` si au moins une a été tranchée.
fn admit_endorsed(
    graph: &mut VersionGraph,
    loose: &GroupState,
    pending: &mut Vec<(VersionId, SignedVersion)>,
    ex_member: &mut BTreeSet<VersionId>,
    endorsed: &BTreeSet<VersionId>,
    report: &mut VersionsReport,
    accepted: &mut Vec<SignedVersion>,
) -> bool {
    let mut admitted = false;
    let mut next = Vec::new();
    let mut rest = Vec::new();
    for (id, v) in std::mem::take(pending) {
        if ex_member.contains(&id) && endorsed.contains(&id) {
            next.push((id, v));
        } else {
            rest.push((id, v));
        }
    }
    for (id, v) in next {
        match graph.insert(loose, v.clone()) {
            Ok(Inserted::New) => {
                report.added.push(id);
                accepted.push(v);
                admitted = true;
            }
            Ok(Inserted::AlreadyKnown) => {
                report.known += 1;
                admitted = true;
            }
            Err(VersionError::ParentUnknown(_)) => rest.push((id, v)),
            Err(e) => {
                report.rejected.push((id, e.to_string()));
                admitted = true;
            }
        }
        ex_member.remove(&id);
    }
    *pending = rest;
    admitted
}

/// Ce qui reste en attente est refusé, avec la raison.
fn reject_leftovers(
    pending: Vec<(VersionId, SignedVersion)>,
    ex_member: &BTreeSet<VersionId>,
    report: &mut VersionsReport,
) {
    for (id, v) in pending {
        let why = if ex_member.contains(&id) {
            VersionError::NotMember.to_string()
        } else {
            VersionError::ParentUnknown(v.header.parent.unwrap_or(id)).to_string()
        };
        report.rejected.push((id, why));
    }
}

impl Group {
    /// Ingère des en-têtes de version reçus d'un pair (voir l'en-tête du module pour les anciens membres).
    /// Chaque version acceptée est écrite sur le disque ; une erreur disque interrompt et est renvoyée (les
    /// versions déjà écrites restent valables).
    pub fn add_versions(&mut self, batch: Vec<SignedVersion>) -> Result<VersionsReport, StoreError> {
        let mut loose = self.state.clone();
        loose.members = self.ever.clone();
        let strict = self.state.clone();
        let (accepted, report) = insert_batch(&mut self.graph, &strict, &loose, batch);
        for v in &accepted {
            self.write_version(v)?;
        }
        self.remove_evicted();
        Ok(report)
    }

    /// Ajoute une version (la nôtre ou une reçue). `Err` si elle est refusée.
    pub fn add_version(&mut self, v: SignedVersion) -> Result<Inserted, StoreError> {
        let r = self.graph.insert(&self.state, v.clone())?;
        if r == Inserted::New {
            self.write_version(&v)?;
        }
        self.remove_evicted();
        Ok(r)
    }

    /// Efface du disque les versions évincées par les quotas (échec ignoré : elles seraient écartées au rechargement
    /// par le même quota, ou simplement retrouvées).
    pub(super) fn remove_evicted(&mut self) {
        for id in self.graph.take_evicted() {
            let _ = fs::remove_file(self.dir.join("versions").join(format!("{id}.json")));
        }
    }

    /// Heure locale (secondes Unix) à laquelle cette version est arrivée sur ce PC : la date du fichier
    /// `versions/<id>.json`, écrit une seule fois à la réception (atomiquement). Ce n'est jamais `created_at`, que
    /// l'auteur déclare lui-même. `None` : version inconnue, ou date illisible (l'appelant la traite comme « maintenant »).
    /// Une copie du dossier du groupe ne fait que rajeunir la date, donc rallonger la durée de garde.
    pub fn received_at(&self, id: &VersionId) -> Option<u64> {
        let path = self.dir.join("versions").join(format!("{id}.json"));
        let t = fs::metadata(path).and_then(|m| m.modified()).ok()?;
        t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
    }

    pub(super) fn write_version(&self, v: &SignedVersion) -> Result<(), StoreError> {
        let path = self.dir.join("versions").join(format!("{}.json", v.id()));
        let data = serde_json::to_vec(v).expect("sérialisation JSON de types simples");
        write_atomic(&path, &data, false).map_err(io_err(format!("écriture de {}", path.display())))
    }
}
