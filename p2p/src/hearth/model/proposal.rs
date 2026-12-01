//! Proposition d'opération et recueil des votes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    canonical_body, hex_bytes, op_hash, sig_list, sign_domain, verify_domain, verify_signatures, GroupOp, GroupState,
    HearthSigner, ModelError, OpHash, Sig, SignedOp, MAX_MEMBERS, OP_DOMAIN,
};
use crate::presence::PeerKey;

/// Opération en attente de signatures : chacun vote à son prochain lancement, la proposition devient une
/// [`SignedOp`] quand le seuil est atteint. Elle est liée à la tête de chaîne qui l'a vue naître : si la chaîne
/// avance, elle est périmée (`StaleProposal`) et doit être refaite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub op_seq: u64,
    #[serde(with = "hex_bytes")]
    pub prev: OpHash,
    pub op: GroupOp,
    #[serde(with = "sig_list")]
    pub sigs: Vec<(PeerKey, Sig)>,
}

impl Proposal {
    /// Nouvelle proposition sans signature, après les règles de l'opération.
    pub fn new(state: &GroupState, op: GroupOp) -> Result<Self, ModelError> {
        state.validate_op(&op)?;
        Ok(Self { op_seq: state.next_op_seq(), prev: state.head, op, sigs: Vec::new() })
    }

    /// Identifiant de la proposition : l'empreinte de l'opération qu'elle deviendra (les votes s'y réfèrent).
    pub fn id(&self) -> OpHash {
        op_hash(self.op_seq, &self.prev, &self.op)
    }

    fn check_base(&self, state: &GroupState) -> Result<(), ModelError> {
        if self.op_seq != state.next_op_seq() || self.prev != state.head {
            return Err(ModelError::StaleProposal);
        }
        Ok(())
    }

    /// Valide une proposition reçue : base, règles de l'opération, signatures (toutes valides, de membres).
    pub fn validate(&self, state: &GroupState) -> Result<(), ModelError> {
        self.check_base(state)?;
        state.validate_op(&self.op)?;
        let signers = verify_signatures(&canonical_body(self.op_seq, &self.prev, &self.op), &self.sigs)?;
        if signers.iter().any(|k| !state.is_member(k)) {
            return Err(ModelError::NotMember);
        }
        if let GroupOp::ContinueWithout { absent, .. } = &self.op {
            if signers.contains(absent) {
                return Err(ModelError::AbsentCannotVote);
            }
        }
        Ok(())
    }

    /// Ajoute le vote de `key` (message `Vote { proposal_id, sig }`). `Ok(true)` si le vote est nouveau,
    /// `Ok(false)` s'il était déjà là.
    pub fn add_vote(&mut self, state: &GroupState, key: PeerKey, sig: Sig) -> Result<bool, ModelError> {
        self.check_base(state)?;
        state.validate_op(&self.op)?;
        if !state.is_member(&key) {
            return Err(ModelError::NotMember);
        }
        if let GroupOp::ContinueWithout { absent, .. } = &self.op {
            if *absent == key {
                return Err(ModelError::AbsentCannotVote);
            }
        }
        if !verify_domain(&key, OP_DOMAIN, &canonical_body(self.op_seq, &self.prev, &self.op), &sig) {
            return Err(ModelError::BadSignature);
        }
        if self.sigs.iter().any(|(k, _)| *k == key) {
            return Ok(false);
        }
        if self.sigs.len() >= MAX_MEMBERS {
            return Err(ModelError::TooManySignatures);
        }
        self.sigs.push((key, sig));
        Ok(true)
    }

    /// Signature de `signer` sur cette proposition (à envoyer en `Vote`), sans l'ajouter.
    pub fn sign(&self, signer: &dyn HearthSigner) -> Sig {
        sign_domain(signer, OP_DOMAIN, &canonical_body(self.op_seq, &self.prev, &self.op))
    }

    /// Vote de `signer` (ajouté à la proposition).
    pub fn vote(&mut self, state: &GroupState, signer: &dyn HearthSigner) -> Result<bool, ModelError> {
        let sig = self.sign(signer);
        self.add_vote(state, signer.peer_key(), sig)
    }

    fn signers(&self) -> BTreeSet<PeerKey> {
        self.sigs.iter().map(|(k, _)| *k).collect()
    }

    /// `(votes éligibles, votes nécessaires)`, pour afficher « 2 sur 3 ».
    pub fn approvals(&self, state: &GroupState) -> (usize, usize) {
        let have = self.signers().iter().filter(|k| state.is_member(k)).count();
        (have, state.votes_needed(&self.op))
    }

    /// Le seuil est-il atteint ?
    pub fn is_ready(&self, state: &GroupState) -> bool {
        self.check_base(state).is_ok() && state.check_authorization(&self.op, &self.signers()).is_ok()
    }

    /// Transforme la proposition en opération signée si le seuil est atteint.
    pub fn into_signed(self, state: &GroupState) -> Result<SignedOp, ModelError> {
        self.check_base(state)?;
        if self.sigs.is_empty() {
            return Err(ModelError::NoSignature);
        }
        state.check_authorization(&self.op, &self.signers())?;
        Ok(SignedOp { op_seq: self.op_seq, prev: self.prev, op: self.op, sigs: self.sigs })
    }
}
