//! Requêtes sur le graphe : têtes, fourches, ascendance, branches mises de côté.

use std::collections::BTreeSet;

use super::{BlobHash, SideBranch, SignedVersion, VersionGraph, VersionId, VersionKind};
use crate::hearth::model::GroupState;
use crate::presence::PeerKey;

impl VersionGraph {
    /// Têtes de l'époque courante, la plus récente d'abord (numéro décroissant, puis identifiant).
    ///
    /// Les versions des époques précédentes ne sont jamais tête ; si l'époque courante n'a encore aucune
    /// version, la tête est sa base (si on la connaît).
    pub fn heads(&self, state: &GroupState) -> Vec<&SignedVersion> {
        let mut heads: Vec<(&VersionId, &SignedVersion)> =
            self.versions.iter().filter(|(id, v)| v.header.epoch == state.epoch && !self.has_children(id)).collect();
        if heads.is_empty() && state.epoch > 0 {
            if let Some(base) = state.base_for_epoch(state.epoch) {
                if let Some((id, v)) = self.versions.get_key_value(&base) {
                    heads.push((id, v));
                }
            }
        }
        heads.sort_by(|a, b| b.1.header.number.cmp(&a.1.header.number).then(a.0.cmp(b.0)));
        heads.into_iter().map(|(_, v)| v).collect()
    }

    /// Plusieurs têtes : le groupe doit choisir.
    pub fn is_fork(&self, state: &GroupState) -> bool {
        self.heads(state).len() > 1
    }

    /// Têtes qui comptent encore : les têtes brutes ([`VersionGraph::heads`]) sans celles qu'une résolution de fourche a
    /// absorbées. Une tête brute est absorbée quand l'ascendance d'une autre tête contient une `Restore` de son monde
    /// (même collection) : la résolution a posé cette `Restore` sur l'autre branche, puis la partie a continué
    /// dessus. Sans cette règle, la tête gardée et les `Restore` de la résolution redeviendraient une fourche à la
    /// première partie suivante. Même ordre que [`VersionGraph::heads`].
    pub fn open_heads(&self, state: &GroupState) -> Vec<&SignedVersion> {
        let raw = self.heads(state);
        if raw.len() < 2 {
            return raw;
        }
        let ids: Vec<VersionId> = raw.iter().map(|v| v.id()).collect();
        raw.into_iter()
            .enumerate()
            .filter(|(i, h)| {
                let hid = ids[*i];
                let h_is_restore = matches!(h.header.kind, VersionKind::Restore { .. });
                !ids.iter().enumerate().any(|(j, other)| {
                    if j == *i {
                        return false;
                    }
                    let anc = self.ancestry(other);
                    // Une `Restore` encore tête n'est absorbée que par un ancêtre strict d'une autre tête qui porte son
                    // monde (deux `Restore` jumelles ne s'absorbent pas l'une l'autre) ; une autre tête, par une
                    // `Restore` de son monde, y compris la tête elle-même.
                    let skip = usize::from(h_is_restore);
                    anc.iter().skip(skip).filter(|a| **a != hid).filter_map(|a| self.versions.get(a)).any(|a| {
                        (h_is_restore || matches!(a.header.kind, VersionKind::Restore { .. }))
                            && a.header.collection == h.header.collection
                    })
                })
            })
            .map(|(_, h)| h)
            .collect()
    }

    /// Têtes distinctes à présenter : [`VersionGraph::open_heads`], une seule par monde (collection), la plus avancée.
    /// Plus d'une : fourche.
    pub fn effective_heads(&self, state: &GroupState) -> Vec<&SignedVersion> {
        let mut by_world: std::collections::BTreeMap<BlobHash, &SignedVersion> = std::collections::BTreeMap::new();
        for v in self.open_heads(state) {
            match by_world.get(&v.header.collection) {
                Some(cur)
                    if (cur.header.number, std::cmp::Reverse(cur.id()))
                        >= (v.header.number, std::cmp::Reverse(v.id())) => {}
                _ => {
                    by_world.insert(v.header.collection, v);
                }
            }
        }
        let mut out: Vec<&SignedVersion> = by_world.into_values().collect();
        out.sort_by(|a, b| b.header.number.cmp(&a.header.number).then(a.id().cmp(&b.id())));
        out
    }

    /// La tête la plus avancée (numéro le plus haut ; à égalité, l'identifiant le plus petit), si elle existe.
    pub fn latest_by_number(&self, state: &GroupState) -> Option<&SignedVersion> {
        self.heads(state).into_iter().next()
    }

    /// Ancêtres connus de `id`, `id` compris, du plus récent au plus ancien. Vide si `id` est inconnu.
    pub fn ancestry(&self, id: &VersionId) -> Vec<VersionId> {
        let mut out = Vec::new();
        let mut cur = Some(*id);
        while let Some(c) = cur {
            let Some(v) = self.versions.get(&c) else { break };
            out.push(c);
            cur = v.header.parent;
            if out.len() > self.versions.len() {
                break; // garde-fou : l'insertion garantit l'absence de cycle
            }
        }
        out
    }

    /// `ancestor` est-il `id` ou l'un de ses ancêtres connus ?
    pub fn is_ancestor(&self, ancestor: &VersionId, id: &VersionId) -> bool {
        self.ancestry(id).contains(ancestor)
    }

    /// Dernier point de reprise de l'époque courante signé par `author` (le plus haut numéro).
    pub fn latest_checkpoint_by(&self, state: &GroupState, author: &PeerKey) -> Option<&SignedVersion> {
        self.versions
            .iter()
            .filter(|(_, v)| {
                v.header.kind == VersionKind::Checkpoint && v.header.author == *author && v.header.epoch == state.epoch
            })
            .max_by(|a, b| a.1.header.number.cmp(&b.1.header.number).then(b.0.cmp(a.0)))
            .map(|(_, v)| v)
    }

    /// Pointes des époques révolues qui ne sont pas la tête : branches stockées, restaurables, jamais tête.
    /// Triées par numéro décroissant puis identifiant.
    pub fn side_branches(&self, state: &GroupState) -> Vec<SideBranch> {
        let heads = self.heads(state);
        let head_ids: BTreeSet<VersionId> = heads.iter().map(|v| v.id()).collect();
        let mainline: BTreeSet<VersionId> =
            if heads.len() == 1 { self.ancestry(&heads[0].id()).into_iter().collect() } else { BTreeSet::new() };
        let mut out: Vec<SideBranch> = self
            .versions
            .iter()
            .filter(|(id, v)| v.header.epoch < state.epoch && !self.has_children(id) && !head_ids.contains(id))
            .map(|(id, v)| SideBranch {
                tip: *id,
                author: v.header.author,
                number: v.header.number,
                epoch: v.header.epoch,
                fork_point: self.ancestry(id).into_iter().find(|a| mainline.contains(a)),
            })
            .collect();
        out.sort_by(|a, b| b.number.cmp(&a.number).then(a.tip.cmp(&b.tip)));
        out
    }
}
