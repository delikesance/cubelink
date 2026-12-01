//! Propositions en attente, votes et quotas.

use std::collections::BTreeMap;
use std::fs;

use super::{
    io_err, unix_now, write_atomic, Group, StoreError, MAX_PROPOSALS, MAX_PROPOSE_PER_HOUR, PROPOSAL_TTL_SECS,
};
use crate::hearth::model::{GroupOp, OpHash, Proposal, Sig, SignedOp, MAX_MEMBERS};
use crate::hearth::version::SignedVersion;
use crate::presence::PeerKey;

/// Statut d'une proposition après un ajout ou un vote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProposalStatus {
    pub id: OpHash,
    /// Votes éligibles reçus.
    pub approvals: usize,
    /// Votes nécessaires.
    pub needed: usize,
    /// Le seuil est atteint : [`Group::finalize`] peut la transformer en opération.
    pub ready: bool,
}

/// Ce que vise une proposition : deux propositions du même auteur sur la même cible se remplacent.
pub(super) fn proposal_target(op: &GroupOp) -> String {
    match op {
        GroupOp::Create { .. } => "create".into(),
        GroupOp::AddMember { key } | GroupOp::RemoveMember { key } => format!("membre:{}", hex::encode(key)),
        GroupOp::ContinueWithout { absent, .. } => format!("absent:{}", hex::encode(absent)),
        GroupOp::PackUpdate { .. } => "pack".into(),
        GroupOp::SetGovernance { .. } => "gouvernance".into(),
        GroupOp::Leave => "depart".into(),
    }
}

impl Group {
    // --- propositions -------------------------------------------------------------------------------

    pub fn proposals(&self) -> impl Iterator<Item = &Proposal> {
        self.proposals.values()
    }

    pub fn proposal(&self, id: &OpHash) -> Option<&Proposal> {
        self.proposals.get(id)
    }

    pub(super) fn status_of(&self, p: &Proposal) -> ProposalStatus {
        let (approvals, needed) = p.approvals(&self.state);
        ProposalStatus { id: p.id(), approvals, needed, ready: p.is_ready(&self.state) }
    }

    pub(super) fn write_proposal(&self, p: &Proposal) -> Result<(), StoreError> {
        let path = self.dir.join("proposals").join(format!("{}.json", hex::encode(p.id())));
        let data = serde_json::to_vec(p).expect("sérialisation JSON de types simples");
        write_atomic(&path, &data, false).map_err(io_err(format!("écriture de {}", path.display())))
    }

    /// Enregistre une proposition de `proposer` (nous, ou le pair qui l'a envoyée) après validation, ou fusionne ses
    /// votes avec celle qu'on a déjà (même identifiant).
    ///
    /// Une nouvelle proposition doit porter la signature de son auteur en premier ; l'auteur n'en garde qu'une ouverte
    /// par cible (la nouvelle remplace l'ancienne), n'en émet pas plus de [`MAX_PROPOSE_PER_HOUR`] par heure, et le
    /// groupe en garde au plus [`MAX_PROPOSALS`] (la plus ancienne de l'auteur le plus bavard est évincée). Les
    /// propositions de plus de 14 jours sont retirées.
    pub fn put_proposal(&mut self, p: Proposal, proposer: &PeerKey) -> Result<ProposalStatus, StoreError> {
        self.put_proposal_at(p, proposer, unix_now())
    }

    /// Comme [`Group::put_proposal`], à l'heure locale `now` (secondes Unix).
    pub fn put_proposal_at(&mut self, p: Proposal, proposer: &PeerKey, now: u64) -> Result<ProposalStatus, StoreError> {
        p.validate(&self.state)?;
        self.check_continue_base(&p.op, false, None)?;
        self.purge_expired_proposals(now);
        let id = p.id();
        let mut merged = self.proposals.get(&id).cloned();
        match merged.as_mut() {
            Some(mine) => {
                for (k, s) in &p.sigs {
                    mine.add_vote(&self.state, *k, *s)?;
                }
            }
            None => {
                if p.sigs.first().map(|s| &s.0) != Some(proposer) {
                    return Err(StoreError::ProposerNotSigned);
                }
                let log = self.propose_log.entry(*proposer).or_default();
                log.retain(|t| now.saturating_sub(*t) < 3600);
                if log.len() >= MAX_PROPOSE_PER_HOUR {
                    return Err(StoreError::TooManyProposals);
                }
                log.push(now);
                if self.propose_log.len() > 4 * MAX_MEMBERS {
                    self.propose_log.retain(|_, v| v.last().is_some_and(|t| now.saturating_sub(*t) < 3600));
                }
                // Une seule proposition ouverte par auteur et par cible : la nouvelle remplace l'ancienne.
                let target = proposal_target(&p.op);
                let same: Vec<OpHash> = self
                    .proposals
                    .iter()
                    .filter(|(_, q)| q.sigs.first().map(|s| &s.0) == Some(proposer) && proposal_target(&q.op) == target)
                    .map(|(qid, _)| *qid)
                    .collect();
                for old in same {
                    self.drop_proposal(&old);
                }
                while self.proposals.len() >= MAX_PROPOSALS {
                    let Some(victim) = self.eviction_victim() else { break };
                    self.drop_proposal(&victim);
                }
                merged = Some(p);
            }
        }
        let merged = merged.ok_or(StoreError::UnknownProposal)?;
        self.write_proposal(&merged)?;
        let status = self.status_of(&merged);
        self.proposals.insert(id, merged);
        self.proposal_times.entry(id).or_insert(now);
        Ok(status)
    }

    /// La proposition à évincer : la plus ancienne de l'auteur qui en a le plus.
    pub(super) fn eviction_victim(&self) -> Option<OpHash> {
        let mut per_author: BTreeMap<PeerKey, usize> = BTreeMap::new();
        for q in self.proposals.values() {
            if let Some((k, _)) = q.sigs.first() {
                *per_author.entry(*k).or_default() += 1;
            }
        }
        self.proposals
            .iter()
            .max_by_key(|(id, q)| {
                let count = q.sigs.first().and_then(|(k, _)| per_author.get(k)).copied().unwrap_or(0);
                let age = std::cmp::Reverse(self.proposal_times.get(*id).copied().unwrap_or(0));
                (count, age)
            })
            .map(|(id, _)| *id)
    }

    pub(super) fn drop_proposal(&mut self, id: &OpHash) {
        self.proposals.remove(id);
        self.proposal_times.remove(id);
        let _ = fs::remove_file(self.dir.join("proposals").join(format!("{}.json", hex::encode(id))));
    }

    /// Contrôle la base d'un `ContinueWithout` contre notre graphe : si nous la connaissons, elle doit être de l'époque
    /// courante. Elle n'a pas à être une feuille : quand la tête est celle de l'absent et que son contenu manque, on
    /// repart d'un de ses ancêtres.
    ///
    /// `require_known` : refuse aussi une base que nous n'avons pas. `complete` (avant de signer un vote ou d'émettre
    /// une proposition, jamais à la réception) dit si le monde d'une version est en entier sur ce PC : la base doit
    /// l'être, et aucune version plus récente qui en descend (même période) ne doit l'être non plus, sinon on la
    /// perdrait alors que le groupe peut en repartir. Sans effet pour les autres opérations.
    pub fn check_continue_base(
        &self,
        op: &GroupOp,
        require_known: bool,
        complete: Option<&dyn Fn(&SignedVersion) -> bool>,
    ) -> Result<(), StoreError> {
        let GroupOp::ContinueWithout { base_version, .. } = op else { return Ok(()) };
        let Some(base) = self.graph.get(base_version) else {
            return if require_known {
                Err(StoreError::BadContinueBase("elle n'est pas connue de ce PC"))
            } else {
                Ok(())
            };
        };
        if base.header.epoch != self.state.epoch {
            return Err(StoreError::BadContinueBase("elle ne fait pas partie de la période en cours"));
        }
        let Some(complete) = complete else { return Ok(()) };
        if !complete(base) {
            return Err(StoreError::BadContinueBase("son contenu n'est pas complet sur ce PC"));
        }
        let newer_complete = self.graph.iter().any(|(id, v)| {
            id != base_version
                && v.header.epoch == self.state.epoch
                && self.graph.is_ancestor(base_version, id)
                && complete(v)
        });
        if newer_complete {
            return Err(StoreError::BadContinueBase(
                "une version plus récente et complète en descend : repartez de celle-là",
            ));
        }
        Ok(())
    }

    /// Retire les propositions reçues il y a plus de 14 jours.
    pub(super) fn purge_expired_proposals(&mut self, now: u64) {
        let old: Vec<OpHash> = self
            .proposal_times
            .iter()
            .filter(|(_, t)| now.saturating_sub(**t) > PROPOSAL_TTL_SECS)
            .map(|(id, _)| *id)
            .collect();
        for id in old {
            self.drop_proposal(&id);
        }
    }

    /// Ajoute le vote de `key` à la proposition `id`.
    pub fn add_vote(&mut self, id: &OpHash, key: PeerKey, sig: Sig) -> Result<ProposalStatus, StoreError> {
        let mut p = self.proposals.get(id).cloned().ok_or(StoreError::UnknownProposal)?;
        if p.add_vote(&self.state, key, sig)? {
            self.write_proposal(&p)?;
        }
        let status = self.status_of(&p);
        self.proposals.insert(*id, p);
        Ok(status)
    }

    /// Transforme une proposition qui a atteint son seuil en opération de la chaîne.
    pub fn finalize(&mut self, id: &OpHash) -> Result<SignedOp, StoreError> {
        let p = self.proposals.get(id).cloned().ok_or(StoreError::UnknownProposal)?;
        let op = p.into_signed(&self.state)?;
        self.append_op(&op)?;
        Ok(op)
    }

    /// Retire les propositions que l'avancée de la chaîne a rendues périmées.
    pub(super) fn purge_stale_proposals(&mut self) {
        let state = &self.state;
        let stale: Vec<OpHash> =
            self.proposals.iter().filter(|(_, p)| p.validate(state).is_err()).map(|(id, _)| *id).collect();
        for id in stale {
            self.drop_proposal(&id);
        }
    }
}
