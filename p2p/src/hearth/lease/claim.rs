//! Prise du bail en deux phases : claim, verrou du témoin, quorum.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::{duel, rank_leases, ClaimLock, Lease, LeaseError, LeaseId, LeaseTable, CLAIM_LOCK_TTL};
use crate::hearth::model::{hex_bytes, GroupId, GroupState};
use crate::hearth::version::{VersionGraph, VersionId};
use crate::presence::PeerKey;

// ---------------------------------------------------------------------------------------------------------
// Prise du bail en deux phases
// ---------------------------------------------------------------------------------------------------------

/// `LeaseClaim` : « je veux héberger ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub group_id: GroupId,
    #[serde(with = "hex_bytes")]
    pub lease_id: LeaseId,
    #[serde(with = "hex_bytes")]
    pub holder: PeerKey,
    #[serde(with = "hex_bytes")]
    pub device_id: PeerKey,
    pub base_version: Option<VersionId>,
    /// Numéro de la base (0 sans base) : redondant, contrôlé contre l'en-tête local.
    pub base_number: u64,
    pub epoch: u64,
}

impl Claim {
    /// Le claim qui précède le bail `lease` (même `lease_id`, même base, même époque).
    pub fn of(lease: &Lease) -> Self {
        Self {
            group_id: lease.group_id,
            lease_id: lease.lease_id,
            holder: lease.holder,
            device_id: lease.device_id,
            base_version: lease.base_version,
            base_number: lease.base_number,
            epoch: lease.epoch,
        }
    }

    /// Contrôle d'un claim reçu de `from` : groupe, émetteur = titulaire = appareil, membre, époque courante, base
    /// cohérente avec notre graphe.
    pub fn check_received(&self, state: &GroupState, graph: &VersionGraph, from: &PeerKey) -> Result<(), LeaseError> {
        if self.group_id != state.id {
            return Err(LeaseError::WrongGroup);
        }
        if !state.is_member(&self.holder) {
            return Err(LeaseError::NotMember);
        }
        if self.holder != *from || self.device_id != *from {
            return Err(LeaseError::SenderMismatch);
        }
        if self.epoch != state.epoch {
            return Err(LeaseError::WrongEpoch);
        }
        if self.base_version.is_none() != (self.base_number == 0) {
            return Err(LeaseError::BadBase);
        }
        if let Some(v) = self.base_version.as_ref().and_then(|b| graph.get(b)) {
            if v.header.group_id != self.group_id || v.header.number != self.base_number {
                return Err(LeaseError::BadBase);
            }
        }
        Ok(())
    }
}

/// Raison d'une fin de partie (`LeaseRelease`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReleaseReason {
    /// Fin normale : le monde est publié.
    Stopped,
    /// L'hôte cède la main à un autre membre (ou perd un départage) sans rien publier.
    Handover,
    /// Arrêt de la machine : la version est publiée au démarrage suivant.
    Shutdown,
    /// Veille, ou auto-exclusion après veille.
    Suspend,
    /// Le serveur est mort.
    Crashed { mod_hint: Option<String> },
}

/// Ce que le témoin a déjà vu : un bail, ou le claim qu'il garde comme verrou.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    Lease,
    Claim,
}

/// `ClaimConflict` : le bail ou le claim déjà vu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimConflict {
    pub kind: ConflictKind,
    #[serde(with = "hex_bytes")]
    pub holder: PeerKey,
    #[serde(with = "hex_bytes")]
    pub lease_id: LeaseId,
    pub base_version: Option<VersionId>,
    pub base_number: u64,
}

/// Réponse d'un témoin à un [`Claim`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimReply {
    Ack,
    Conflict(ClaimConflict),
}

impl LeaseTable {
    /// Un témoin reçoit un [`Claim`] de `from`. Réponse :
    /// * `Conflict(Lease)` si un bail valide d'un autre titulaire est déjà connu (il faut le rejoindre) ;
    /// * `Conflict(Claim)` si ce témoin garde déjà le claim d'une autre partie comme verrou (le **premier** claim
    ///   garde le verrou jusqu'au premier bail de sa partie, à défaut [`CLAIM_LOCK_TTL`]) ;
    /// * sinon il prend le verrou et répond `Ack`.
    ///
    /// Le candidat prend aussi le verrou pour lui-même ([`LeaseTable::lock_own_claim`]) : il ne peut pas acquitter un
    /// concurrent après avoir lancé son propre claim.
    pub fn claim(
        &mut self,
        state: &GroupState,
        graph: &VersionGraph,
        from: &PeerKey,
        claim: &Claim,
        now: Instant,
    ) -> Result<ClaimReply, LeaseError> {
        claim.check_received(state, graph, from)?;
        Ok(self.lock_claim(graph, claim, now).map_or(ClaimReply::Ack, ClaimReply::Conflict))
    }

    /// Le candidat verrouille son propre claim avant de l'envoyer. `Some(conflit)` : un autre bail ou claim a déjà la
    /// main sur ce PC.
    pub fn lock_own_claim(&mut self, graph: &VersionGraph, claim: &Claim, now: Instant) -> Option<ClaimConflict> {
        self.lock_claim(graph, claim, now)
    }

    fn lock_claim(&mut self, graph: &VersionGraph, claim: &Claim, now: Instant) -> Option<ClaimConflict> {
        if let Some(l) =
            rank_leases(self.active(&claim.group_id, now), graph).into_iter().find(|l| l.holder != claim.holder)
        {
            return Some(ClaimConflict {
                kind: ConflictKind::Lease,
                holder: l.holder,
                lease_id: l.lease_id,
                base_version: l.base_version,
                base_number: l.base_number,
            });
        }
        if let Some(lock) = self.locks.get(&claim.group_id) {
            let fresh = now.saturating_duration_since(lock.at) < CLAIM_LOCK_TTL;
            if fresh && lock.claim.lease_id != claim.lease_id {
                let c = &lock.claim;
                return Some(ClaimConflict {
                    kind: ConflictKind::Claim,
                    holder: c.holder,
                    lease_id: c.lease_id,
                    base_version: c.base_version,
                    base_number: c.base_number,
                });
            }
            if fresh {
                return None;
            }
        }
        self.locks.insert(claim.group_id, ClaimLock { claim: claim.clone(), at: now });
        None
    }

    /// Le candidat renonce (conflit, échec) : son verrou tombe ici.
    pub fn unlock_claim(&mut self, group: &GroupId, lease_id: &LeaseId) {
        if self.locks.get(group).is_some_and(|l| l.claim.lease_id == *lease_id) {
            self.locks.remove(group);
        }
    }

    /// Claim gardé comme verrou par ce témoin (pour les tests et le diagnostic).
    pub fn locked_claim(&self, group: &GroupId, now: Instant) -> Option<Claim> {
        self.locks.get(group).filter(|l| now.saturating_duration_since(l.at) < CLAIM_LOCK_TTL).map(|l| l.claim.clone())
    }
}

/// Majorité stricte de `members` membres.
pub fn majority(members: usize) -> usize {
    members / 2 + 1
}

/// Issue de la première phase, vue du candidat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// Les acquittements (le candidat compte pour lui-même) couvrent la majorité stricte des membres : bail **sûr**.
    Safe { acks: usize },
    /// Pas de majorité : bail **au mieux**. L'interface le dit et demande une confirmation explicite.
    BestEffort { acks: usize, needed: usize, members: usize },
    /// Un autre bail ou un claim qui l'emporte : le candidat cède (rejoindre, ou attendre).
    Conflict(ClaimConflict),
}

/// Issue d'un claim : `members` membres actifs du groupe, `remote_acks` acquittements reçus (moi exclu), `conflicts`
/// les `ClaimConflict` reçus. Un bail déjà connu d'un autre titulaire → conflit. Sinon la majorité → **sûr** (aucun
/// concurrent ne peut aussi l'avoir : les témoins n'acquittent que le premier claim). Sinon un claim concurrent qui
/// me bat par [`duel`] → conflit ; sinon **au mieux**.
pub fn claim_outcome(
    mine: &Claim,
    members: usize,
    remote_acks: usize,
    conflicts: &[ClaimConflict],
    graph: &VersionGraph,
) -> ClaimOutcome {
    if let Some(c) = conflicts.iter().filter(|c| c.kind == ConflictKind::Lease).min_by_key(|c| c.holder) {
        return ClaimOutcome::Conflict(c.clone());
    }
    let acks = remote_acks + 1;
    let needed = majority(members);
    if acks >= needed {
        return ClaimOutcome::Safe { acks };
    }
    let winner = conflicts
        .iter()
        .filter(|c| c.holder != mine.holder)
        .filter(|c| !duel((&mine.holder, &mine.base_version), (&c.holder, &c.base_version), graph).0)
        .min_by_key(|c| c.holder);
    match winner {
        Some(c) => ClaimOutcome::Conflict(c.clone()),
        None => ClaimOutcome::BestEffort { acks, needed, members },
    }
}
