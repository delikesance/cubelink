//! Règles d'une opération : validation, autorisation, application, rejeu.

use std::collections::BTreeSet;

use super::{
    canonical_body, verify_domain, Continuation, Governance, GroupOp, GroupState, HearthSigner, ModelError, Proposal,
    Sig, SignedOp, MAX_MEMBERS, MAX_OPS, MIN_ABSENCE_SECS, OP_DOMAIN,
};
use crate::presence::PeerKey;

/// Vérifie toutes les signatures d'un corps et renvoie l'ensemble des signataires.
pub(super) fn verify_signatures(body: &[u8], sigs: &[(PeerKey, Sig)]) -> Result<BTreeSet<PeerKey>, ModelError> {
    if sigs.len() > MAX_MEMBERS {
        return Err(ModelError::TooManySignatures);
    }
    let mut signers = BTreeSet::new();
    for (key, sig) in sigs {
        if !verify_domain(key, OP_DOMAIN, body, sig) {
            return Err(ModelError::BadSignature);
        }
        if !signers.insert(*key) {
            return Err(ModelError::DuplicateSigner);
        }
    }
    Ok(signers)
}
pub(super) fn enough(have: usize, need: usize) -> Result<(), ModelError> {
    if have >= need {
        Ok(())
    } else {
        Err(ModelError::NotAuthorized { have, need })
    }
}
/// Reconstruit l'état d'un groupe en rejouant sa chaîne : numéros, chaînage, signatures et règles de chaque
/// opération sont vérifiés. La moindre irrégularité est une erreur (jamais d'état partiel).
pub fn replay(ops: &[SignedOp]) -> Result<GroupState, ModelError> {
    if ops.len() > MAX_OPS {
        return Err(ModelError::TooManyOps);
    }
    let (first, rest) = ops.split_first().ok_or(ModelError::EmptyChain)?;
    let mut state = GroupState::from_create(first)?;
    for op in rest {
        state.apply(op)?;
    }
    Ok(state)
}

impl GroupState {
    /// Règles de l'opération elle-même, indépendamment de ses signataires.
    pub fn validate_op(&self, op: &GroupOp) -> Result<(), ModelError> {
        match op {
            GroupOp::Create { .. } => Err(ModelError::CreateNotFirst),
            GroupOp::AddMember { key } => {
                if self.members.contains(key) {
                    Err(ModelError::AlreadyMember)
                } else if self.members.len() >= MAX_MEMBERS {
                    Err(ModelError::TooManyMembers)
                } else {
                    Ok(())
                }
            }
            GroupOp::RemoveMember { key } => {
                if !self.members.contains(key) {
                    Err(ModelError::NotMember)
                } else if self.members.len() <= 1 {
                    Err(ModelError::LastMember)
                } else if self.governance == Governance::Creator && *key == self.creator {
                    Err(ModelError::CannotRemoveCreator)
                } else {
                    Ok(())
                }
            }
            GroupOp::ContinueWithout { absent, absent_since, at, .. } => {
                if !self.members.contains(absent) {
                    Err(ModelError::NotMember)
                } else if self.members.len() < 2 {
                    Err(ModelError::NeedsTwoMembers)
                } else if *at < absent_since.saturating_add(MIN_ABSENCE_SECS) {
                    Err(ModelError::AbsenceTooShort)
                } else {
                    Ok(())
                }
            }
            GroupOp::SetGovernance { .. } => {
                if self.governance == Governance::Majority {
                    Err(ModelError::AlreadyMajority)
                } else {
                    Ok(())
                }
            }
            GroupOp::PackUpdate { pack } => {
                pack.validate()?;
                if *pack == self.pack {
                    Err(ModelError::PackUnchanged)
                } else {
                    Ok(())
                }
            }
            GroupOp::Leave => {
                if self.members.len() <= 1 {
                    Err(ModelError::LastMember)
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Les signataires (déjà vérifiés cryptographiquement, tous membres) suffisent-ils pour `op` ?
    pub fn check_authorization(&self, op: &GroupOp, signers: &BTreeSet<PeerKey>) -> Result<(), ModelError> {
        if signers.iter().any(|k| !self.members.contains(k)) {
            return Err(ModelError::NotMember);
        }
        let need = self.votes_needed(op);
        match op {
            GroupOp::Create { .. } => Err(ModelError::CreateNotFirst),
            GroupOp::Leave => {
                if signers.len() == 1 {
                    Ok(())
                } else {
                    Err(ModelError::NotAuthorized { have: signers.len(), need: 1 })
                }
            }
            GroupOp::ContinueWithout { absent, .. } => {
                if signers.contains(absent) {
                    return Err(ModelError::AbsentCannotVote);
                }
                enough(signers.len(), need)
            }
            GroupOp::SetGovernance { at } => {
                if signers.contains(&self.creator) {
                    // Le créateur cède lui-même ; ses signatures ne se mélangent pas à celles d'une prise de pouvoir.
                    return if signers.len() == 1 {
                        Ok(())
                    } else {
                        Err(ModelError::NotAuthorized { have: signers.len(), need: 1 })
                    };
                }
                if !self.creator_dormant(*at) {
                    return Err(ModelError::CreatorNotDormant);
                }
                enough(signers.len(), (self.members.len() - 1) / 2 + 1)
            }
            _ => match self.governance {
                Governance::Creator if signers.contains(&self.creator) => Ok(()),
                Governance::Creator => Err(ModelError::NotAuthorized { have: 0, need: 1 }),
                Governance::Majority => enough(signers.len(), need),
            },
        }
    }

    /// Applique une opération signée (chaînage, signatures, règles). L'état n'est modifié qu'en cas de succès.
    pub fn apply(&mut self, signed: &SignedOp) -> Result<(), ModelError> {
        if signed.op_seq != self.next_op_seq() {
            return Err(ModelError::BadSeq { expected: self.next_op_seq(), got: signed.op_seq });
        }
        if signed.prev != self.head {
            return Err(ModelError::BrokenChain);
        }
        if signed.sigs.is_empty() {
            return Err(ModelError::NoSignature);
        }
        let body = canonical_body(signed.op_seq, &signed.prev, &signed.op);
        let signers = verify_signatures(&body, &signed.sigs)?;
        self.validate_op(&signed.op)?;
        self.check_authorization(&signed.op, &signers)?;

        match &signed.op {
            GroupOp::Create { .. } => return Err(ModelError::CreateNotFirst),
            GroupOp::AddMember { key } => {
                self.members.insert(*key);
            }
            GroupOp::RemoveMember { key } => {
                self.members.remove(key);
            }
            GroupOp::ContinueWithout { absent, base_version, at, .. } => {
                self.epoch += 1;
                self.base_version = Some(*base_version);
                self.continuations.push(Continuation {
                    epoch: self.epoch,
                    absent: *absent,
                    base_version: *base_version,
                    op_seq: signed.op_seq,
                    at: *at,
                });
            }
            GroupOp::SetGovernance { .. } => self.governance = Governance::Majority,
            GroupOp::PackUpdate { pack } => self.pack = pack.clone(),
            GroupOp::Leave => {
                // `check_authorization` garantit un seul signataire, membre.
                for key in &signers {
                    self.members.remove(key);
                    if *key == self.creator {
                        self.governance = Governance::Majority;
                    }
                }
            }
        }
        self.op_seq = signed.op_seq;
        self.head = signed.hash();
        Ok(())
    }

    /// Signe seul une opération qu'un seul signataire suffit à autoriser (crée une proposition, vote, finalise).
    pub fn sign_single(&self, op: GroupOp, signer: &dyn HearthSigner) -> Result<SignedOp, ModelError> {
        let mut p = Proposal::new(self, op)?;
        p.vote(self, signer)?;
        p.into_signed(self)
    }
}
