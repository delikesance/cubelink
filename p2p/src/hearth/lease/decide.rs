//! Décision du bouton Jouer.

use std::time::{Duration, Instant};

use super::{Lease, LeaseTable};
use crate::hearth::model::GroupState;
use crate::hearth::version::{VersionGraph, VersionId, VersionPoint};
use crate::presence::PeerKey;

/// Un membre joignable et la version la plus avancée qu'il dit avoir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlineMember {
    pub key: PeerKey,
    pub latest: Option<VersionPoint>,
}

/// Ronde `Hello` complète avant une décision : qui a répondu (avec sa version la plus avancée), qui est injoignable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeRound {
    pub answers: Vec<OnlineMember>,
    pub unreachable: Vec<PeerKey>,
    /// Durée de la ronde.
    pub elapsed: Duration,
}

/// Partie mal terminée d'un membre, avec son dernier point de reprise connu de nous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UncleanLease {
    pub holder: PeerKey,
    pub last_checkpoint: Option<VersionId>,
}

/// Entrées de la décision du bouton Jouer.
#[derive(Debug, Clone)]
pub struct DecideInput {
    pub me: PeerKey,
    /// Ma tête locale (`None` : je n'ai aucune version).
    pub my_latest: Option<VersionPoint>,
    /// Baux valides connus (le mien est ignoré), le gagnant du départage en premier (voir [`rank_leases`]).
    pub leases: Vec<Lease>,
    /// Parties mal terminées connues.
    pub unclean: Vec<UncleanLease>,
    /// Membres qui ont répondu à la ronde (moi exclu ; le cas échéant ignoré).
    pub online: Vec<OnlineMember>,
    /// Membres qui n'ont pas répondu à la ronde.
    pub unreachable: Vec<PeerKey>,
    /// Une autre source joignable (gardien du réseau de relais, plus tard).
    pub other_source: bool,
    /// Je suis le seul membre du groupe : rien à attendre d'un autre.
    pub solo: bool,
}

/// Ce que fait le bouton Jouer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Une partie est en cours chez `holder` : s'y connecter.
    Join(PeerKey),
    /// Un membre a une version plus récente : la récupérer d'abord, puis redécider.
    Sync(PeerKey),
    /// Démarrer le serveur sur ce PC (annoncer le bail, attendre `CONFLICT_WAIT`, voir [`arbitrate`]).
    Host,
    /// Aucun membre ni source joignable : le bouton Jouer demande une confirmation explicite avant d'héberger seul
    /// (docs/hearth.md § 1) ; l'hébergement ne part jamais sur le seul clic.
    Blocked,
    /// La partie de `holder` ne s'est pas terminée proprement : le groupe choisit (jouer depuis son dernier
    /// point de reprise, attendre, ou reprendre depuis la dernière version connue).
    Unclean { holder: PeerKey, last_checkpoint: Option<VersionId> },
}

/// Décision au clic sur Jouer, dans cet ordre :
/// 1. un bail valide d'un autre membre : **Rejoindre** (en cas de baux concurrents, le premier de la liste, donc le
///    gagnant du départage) ;
/// 2. un membre joignable a une version plus récente que la mienne : **Synchroniser** (le plus avancé, puis la
///    plus petite clé) ;
/// 3. aucun membre ni source joignable (et groupe non solo) : **Bloqué** (héberger seul demande une confirmation) ;
/// 4. une partie mal terminée : **Unclean** (le plus petit titulaire s'il y en a plusieurs) ;
/// 5. sinon **Héberger**.
pub fn decide(input: &DecideInput) -> Decision {
    let me = input.me;
    if let Some(l) = input.leases.iter().find(|l| l.holder != me) {
        return Decision::Join(l.holder);
    }
    let online: Vec<&OnlineMember> = input.online.iter().filter(|m| m.key != me).collect();
    let newer = online
        .iter()
        .filter(|m| m.latest > input.my_latest)
        .max_by(|a, b| a.latest.cmp(&b.latest).then(b.key.cmp(&a.key)));
    if let Some(m) = newer {
        return Decision::Sync(m.key);
    }
    if online.is_empty() && !input.other_source && !input.solo {
        return Decision::Blocked;
    }
    if let Some(u) = input.unclean.iter().filter(|u| u.holder != me).min_by_key(|u| u.holder) {
        return Decision::Unclean { holder: u.holder, last_checkpoint: u.last_checkpoint };
    }
    Decision::Host
}

/// Construit les entrées de [`decide`] depuis l'état du groupe, la table des baux et le graphe des versions,
/// puis décide. `round` : la ronde `Hello` qui vient d'être faite (réponses avec la version la plus avancée annoncée, et
/// injoignables), jamais le seul cache.
pub fn decide_from(
    state: &GroupState,
    graph: &VersionGraph,
    table: &LeaseTable,
    me: &PeerKey,
    round: &ProbeRound,
    other_source: bool,
    now: Instant,
) -> Decision {
    let input = DecideInput {
        me: *me,
        my_latest: graph.latest_by_number(state).map(|v| v.header.point()),
        leases: table.ranked(&state.id, graph, now),
        unclean: table
            .unclean(&state.id, now)
            .into_iter()
            .map(|l| UncleanLease {
                holder: l.holder,
                last_checkpoint: graph.latest_checkpoint_by(state, &l.holder).map(|v| v.id()),
            })
            .collect(),
        online: round.answers.iter().filter(|m| state.is_member(&m.key)).copied().collect(),
        unreachable: round.unreachable.iter().filter(|k| state.is_member(k)).copied().collect(),
        other_source,
        solo: state.members.len() <= 1,
    };
    decide(&input)
}
