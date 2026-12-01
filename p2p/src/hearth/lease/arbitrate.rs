//! Départage de baux concurrents.

use super::{Lease, LeasePhase};
use crate::hearth::version::{VersionGraph, VersionId};
use crate::presence::PeerKey;

/// Résultat du départage de deux hôtes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arbitration {
    /// Mon bail gagne : je garde la main.
    Keep,
    /// Un autre bail gagne : je rejoins sa partie.
    Yield { to: PeerKey },
}

/// Comparaison de deux versions de départ dans le graphe **local**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseOrder {
    /// La base de `a` descend de celle de `b` (ou `b` n'a pas de base et `a` en a une connue) : `a` gagne.
    AWins,
    /// Symétrique : `b` gagne.
    BWins,
    /// Deux branches : c'est une fourche (plus petite clé, fourche marquée).
    Fork,
    /// Bases égales, ou inconnues de nous : aucun avantage (plus petite clé).
    Equal,
}

/// Compare deux bases (jamais par le seul `number`).
pub fn compare_bases(a: &Option<VersionId>, b: &Option<VersionId>, graph: &VersionGraph) -> BaseOrder {
    match (a, b) {
        (Some(x), None) if graph.contains(x) => BaseOrder::AWins,
        (None, Some(y)) if graph.contains(y) => BaseOrder::BWins,
        (Some(x), Some(y)) if x != y && graph.contains(x) && graph.contains(y) => {
            if graph.is_ancestor(y, x) {
                BaseOrder::AWins
            } else if graph.is_ancestor(x, y) {
                BaseOrder::BWins
            } else {
                BaseOrder::Fork
            }
        }
        _ => BaseOrder::Equal,
    }
}

/// Départage de deux candidats : la base descendante gagne, sinon (fourche, ou bases égales) la plus petite clé.
/// Rend `(a gagne, fourche)`.
pub fn duel(
    a: (&PeerKey, &Option<VersionId>),
    b: (&PeerKey, &Option<VersionId>),
    graph: &VersionGraph,
) -> (bool, bool) {
    match compare_bases(a.1, b.1, graph) {
        BaseOrder::AWins => (true, false),
        BaseOrder::BWins => (false, false),
        BaseOrder::Fork => (a.0 < b.0, true),
        BaseOrder::Equal => (a.0 < b.0, false),
    }
}

/// Le bail `a` bat-il `b` ? D'abord la phase (un serveur prêt l'emporte sur un serveur en préparation), puis
/// [`duel`] (ascendance dans le graphe local, puis plus petite clé).
fn beats(a: &Lease, b: &Lease, graph: &VersionGraph) -> bool {
    if a.phase != b.phase {
        return a.phase == LeasePhase::Ready;
    }
    duel((&a.holder, &a.base_version), (&b.holder, &b.base_version), graph).0
}

/// Classe des baux d'un même groupe, le gagnant du départage en premier. Le résultat ne dépend pas de l'ordre
/// d'entrée (la liste est d'abord triée par clé ; à chaque rang, le meilleur reste).
pub fn rank_leases(mut leases: Vec<Lease>, graph: &VersionGraph) -> Vec<Lease> {
    leases.sort_by_key(|l| l.holder);
    leases.dedup_by_key(|l| l.holder);
    let mut out = Vec::with_capacity(leases.len());
    while !leases.is_empty() {
        let mut best = 0;
        for i in 1..leases.len() {
            if beats(&leases[i], &leases[best], graph) {
                best = i;
            }
        }
        out.push(leases.remove(best));
    }
    out
}

/// Départage mon bail et ceux annoncés par d'autres pour le même groupe (voir [`rank_leases`]). Un hôte dont le
/// serveur n'est pas encore prêt cède à tout serveur prêt, quelle que soit sa clé. Résultat indépendant de l'ordre
/// de `others`.
pub fn arbitrate(mine: &Lease, others: &[Lease], graph: &VersionGraph) -> Arbitration {
    arbitrate_marked(mine, others, graph).0
}

/// Comme [`arbitrate`], avec la **marque de fourche** : vrai si mon bail est sur une autre branche que l'un des
/// autres (à base égale, ou descendante, il n'y a pas de fourche). La session qui se termine dans ce cas est une
/// branche visible.
pub fn arbitrate_marked(mine: &Lease, others: &[Lease], graph: &VersionGraph) -> (Arbitration, bool) {
    let others: Vec<&Lease> =
        others.iter().filter(|l| l.group_id == mine.group_id && l.holder != mine.holder).collect();
    let fork = others.iter().any(|o| compare_bases(&mine.base_version, &o.base_version, graph) == BaseOrder::Fork);
    let mut all: Vec<Lease> = others.into_iter().cloned().collect();
    all.push(mine.clone());
    let verdict = match rank_leases(all, graph).first() {
        Some(w) if w.holder != mine.holder => Arbitration::Yield { to: w.holder },
        _ => Arbitration::Keep,
    };
    (verdict, fork)
}
