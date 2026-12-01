//! Table des baux connus : observation, pierres tombales, preuve de service.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{
    rank_leases, Entry, Lease, LeaseError, LeaseId, LeaseTable, Tomb, MAX_GROUPS, MAX_TOMBSTONES,
    MAX_TOMBSTONES_PER_HOLDER, MAX_UNREACHABLE, TOMBSTONE_TTL, UNREACHABLE_FAILS, UNREACHABLE_IGNORE,
    UNREACHABLE_WINDOW,
};
use crate::hearth::model::{GroupId, GroupState};
use crate::hearth::version::VersionGraph;
use crate::presence::PeerKey;

/// Effet d'un bail reçu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    /// Nouveau bail, ou renouvellement plus récent : retenu.
    Accepted,
    /// Répété ou ancien (`seq` pas plus grand pour le même `lease_id`), ou `lease_id` relâché : ignoré.
    Ignored,
    /// Le `lease_id` a été remplacé par une autre partie du même titulaire : ignoré.
    Superseded,
}

impl Entry {
    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.received) >= self.lease.ttl()
    }
}

impl LeaseTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enregistre un bail annoncé par `from` (identité de la connexion). Un bail qui expire chez nous `ttl_secs`
    /// après **cette** réception ; un autre titulaire dont le bail avait expiré (partie mal terminée) est considéré
    /// comme résolu : quelqu'un a pris le relais. Un `lease_id` relâché ou remplacé est ignoré ; pour un même
    /// `lease_id`, un `seq` inférieur ou égal au dernier vu est ignoré ; un nouveau `lease_id` du même titulaire
    /// remplace l'ancien, qui devient une pierre tombale.
    pub fn observe(
        &mut self,
        state: &GroupState,
        graph: &VersionGraph,
        from: &PeerKey,
        lease: Lease,
        now: Instant,
    ) -> Result<Observed, LeaseError> {
        lease.check_received(state, from)?;
        lease.check_base(graph)?;
        if !self.groups.contains_key(&lease.group_id) && self.groups.len() >= MAX_GROUPS {
            return Err(LeaseError::TooManyGroups);
        }
        self.prune_tombstones(now);
        if let Some(t) = self.tombstones.get(&(lease.holder, lease.lease_id)) {
            return Ok(if t.superseded { Observed::Superseded } else { Observed::Ignored });
        }
        let mut replaced = None;
        if let Some(known) = self.groups.get(&lease.group_id).and_then(|e| e.get(&lease.holder)) {
            if known.lease.lease_id == lease.lease_id {
                if lease.seq <= known.lease.seq {
                    return Ok(Observed::Ignored);
                }
            } else {
                replaced = Some((known.lease.lease_id, known.lease.seq));
            }
        }
        let holder = lease.holder;
        if self.locks.get(&lease.group_id).is_some_and(|l| l.claim.lease_id == lease.lease_id) {
            // Le premier bail de cette partie : il protège désormais lui-même, le verrou n'a plus lieu d'être.
            self.locks.remove(&lease.group_id);
        }
        let entries = self.groups.entry(lease.group_id).or_default();
        entries.insert(holder, Entry { lease, received: now });
        entries.retain(|h, e| *h == holder || !e.expired(now));
        if let Some((id, last_seq)) = replaced {
            self.tombstone(holder, id, last_seq, true, now);
        }
        Ok(Observed::Accepted)
    }

    fn prune_tombstones(&mut self, now: Instant) {
        self.tombstones.retain(|_, t| now.saturating_duration_since(t.at) < TOMBSTONE_TTL);
    }

    /// Pierre tombale liée au titulaire : un membre ne peut enterrer que ses propres `lease_id`. Quota par titulaire
    /// (le plus ancien part) puis plafond global.
    fn tombstone(&mut self, holder: PeerKey, id: LeaseId, last_seq: u64, superseded: bool, now: Instant) {
        self.prune_tombstones(now);
        let mine: Vec<_> =
            self.tombstones.iter().filter(|((h, k), _)| *h == holder && *k != id).map(|(k, t)| (*k, t.at)).collect();
        if mine.len() >= MAX_TOMBSTONES_PER_HOLDER {
            if let Some((oldest, _)) = mine.iter().min_by_key(|(_, at)| *at) {
                self.tombstones.remove(oldest);
            }
        }
        if self.tombstones.len() >= MAX_TOMBSTONES {
            if let Some(oldest) = self.tombstones.iter().min_by_key(|(_, t)| t.at).map(|(k, _)| *k) {
                self.tombstones.remove(&oldest);
            }
        }
        self.tombstones.insert((holder, id), Tomb { last_seq, at: now, superseded });
    }

    /// Dernier `seq` d'un `lease_id` fini de ce titulaire, s'il a une pierre tombale vivante.
    pub fn tombstone_of(&self, holder: &PeerKey, id: &LeaseId, now: Instant) -> Option<u64> {
        self.tombstones
            .get(&(*holder, *id))
            .filter(|t| now.saturating_duration_since(t.at) < TOMBSTONE_TTL)
            .map(|t| t.last_seq)
    }

    /// `LeaseRelease { lease_id, last_seq }` reçu du titulaire : la partie s'est terminée proprement. Le `lease_id`
    /// devient une pierre tombale (un `Lease` tardif ne le ressuscite pas) ; le bail connu du titulaire n'est retiré que
    /// s'il porte ce `lease_id` (un relâchement périmé ne touche pas une partie plus récente) ; un verrou de claim du
    /// même `lease_id` tombe aussi. Rend vrai si un bail a été retiré.
    pub fn release_lease(
        &mut self,
        group: &GroupId,
        holder: &PeerKey,
        lease_id: &LeaseId,
        last_seq: u64,
        now: Instant,
    ) -> bool {
        self.tombstone(*holder, *lease_id, last_seq, false, now);
        if self.locks.get(group).is_some_and(|l| l.claim.lease_id == *lease_id && l.claim.holder == *holder) {
            self.locks.remove(group);
        }
        let same = self.groups.get(group).and_then(|e| e.get(holder)).is_some_and(|e| e.lease.lease_id == *lease_id);
        same && self.remove(group, holder)
    }

    /// Retire le bail d'un titulaire sans pierre tombale (il répond à une sonde sans rien héberger : un
    /// `LeaseRelease` s'est perdu).
    pub fn release(&mut self, group: &GroupId, holder: &PeerKey) -> bool {
        self.remove(group, holder)
    }

    /// Annule le bail d'un membre (`ContinueWithout`, ou partie mal terminée que le groupe a tranchée).
    pub fn revoke(&mut self, group: &GroupId, holder: &PeerKey) -> bool {
        self.remove(group, holder)
    }

    fn remove(&mut self, group: &GroupId, holder: &PeerKey) -> bool {
        let Some(entries) = self.groups.get_mut(group) else { return false };
        let removed = entries.remove(holder).is_some();
        if entries.is_empty() {
            self.groups.remove(group);
        }
        removed
    }

    /// Oublie tout ce qu'on sait d'un groupe (groupe quitté).
    pub fn forget_group(&mut self, group: &GroupId) {
        self.groups.remove(group);
        self.locks.remove(group);
        self.unreachable.retain(|(g, _), _| g != group);
    }

    /// Ce titulaire est-il ignoré (son tunnel a échoué deux fois de suite) ?
    fn ignored(&self, group: &GroupId, holder: &PeerKey, now: Instant) -> bool {
        self.unreachable.get(&(*group, *holder)).and_then(|u| u.ignored_until).is_some_and(|t| now < t)
    }

    /// Preuve de service : la connexion au tunnel de `holder` a échoué. Au deuxième échec en trois minutes, son bail est
    /// ignoré quinze minutes. Rend vrai quand le titulaire est maintenant ignoré.
    pub fn report_unreachable(&mut self, group: &GroupId, holder: &PeerKey, now: Instant) -> bool {
        if !self.unreachable.contains_key(&(*group, *holder)) && self.unreachable.len() >= MAX_UNREACHABLE {
            self.unreachable.retain(|_, u| u.ignored_until.is_some_and(|t| now < t));
            if self.unreachable.len() >= MAX_UNREACHABLE {
                return false;
            }
        }
        let u = self.unreachable.entry((*group, *holder)).or_default();
        u.fails.retain(|t| now.saturating_duration_since(*t) < UNREACHABLE_WINDOW);
        u.fails.push(now);
        if u.fails.len() >= UNREACHABLE_FAILS {
            u.fails.clear();
            u.ignored_until = Some(now + UNREACHABLE_IGNORE);
        }
        u.ignored_until.is_some_and(|t| now < t)
    }

    /// La connexion au tunnel de `holder` a réussi : son compte d'échecs repart de zéro.
    pub fn report_reachable(&mut self, group: &GroupId, holder: &PeerKey) {
        self.unreachable.remove(&(*group, *holder));
    }

    /// Baux valides (hors titulaires ignorés), triés par clé de titulaire. Pour le gagnant du départage, voir
    /// [`LeaseTable::ranked`].
    pub fn active(&self, group: &GroupId, now: Instant) -> Vec<Lease> {
        let mut v: Vec<Lease> = self
            .groups
            .get(group)
            .into_iter()
            .flat_map(HashMap::values)
            .filter(|e| !e.expired(now) && !self.ignored(group, &e.lease.holder, now))
            .map(|e| e.lease.clone())
            .collect();
        v.sort_by_key(|l| l.holder);
        v
    }

    /// Baux valides, le gagnant du départage en premier (voir [`rank_leases`]).
    pub fn ranked(&self, group: &GroupId, graph: &VersionGraph, now: Instant) -> Vec<Lease> {
        rank_leases(self.active(group, now), graph)
    }

    /// Un bail valide du groupe (le plus petit titulaire). Sans graphe : pour les cas où un seul bail compte.
    pub fn holder(&self, group: &GroupId, now: Instant) -> Option<Lease> {
        self.active(group, now).into_iter().next()
    }

    /// Le bail valide de ce titulaire, s'il y en a un.
    pub fn lease_of(&self, group: &GroupId, holder: &PeerKey, now: Instant) -> Option<Lease> {
        let e = self.groups.get(group)?.get(holder)?;
        (!e.expired(now) && !self.ignored(group, holder, now)).then(|| e.lease.clone())
    }

    /// Baux expirés sans `LeaseRelease` : parties mal terminées, triées par titulaire.
    pub fn unclean(&self, group: &GroupId, now: Instant) -> Vec<Lease> {
        let mut v: Vec<Lease> = self
            .groups
            .get(group)
            .into_iter()
            .flat_map(HashMap::values)
            .filter(|e| e.expired(now) && !self.ignored(group, &e.lease.holder, now))
            .map(|e| e.lease.clone())
            .collect();
        v.sort_by_key(|l| l.holder);
        v
    }

    /// Temps restant avant l'expiration du bail d'un titulaire (`None` s'il est inconnu ou déjà expiré).
    pub fn remaining(&self, group: &GroupId, holder: &PeerKey, now: Instant) -> Option<Duration> {
        let e = self.groups.get(group)?.get(holder)?;
        e.lease.ttl().checked_sub(now.saturating_duration_since(e.received)).filter(|d| !d.is_zero())
    }
}
