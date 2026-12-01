//! État d'un groupe : gouvernance, continuations et accès de lecture.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    canonical_body, check_create, hex_bytes, hex_key_set, verify_signatures, GroupId, GroupOp, ModelError, OpHash,
    PackPin, SignedOp, DORMANCY_SECS, GENESIS_PREV,
};
use crate::hearth::version::VersionId;
use crate::presence::PeerKey;

/// Qui peut décider des changements du groupe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Governance {
    /// Le créateur seul.
    Creator,
    /// Majorité stricte des membres.
    Majority,
}

/// Passage à une nouvelle époque (`ContinueWithout`), conservé pour classer les versions du monde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Continuation {
    /// Époque qui commence.
    pub epoch: u64,
    #[serde(with = "hex_bytes")]
    pub absent: PeerKey,
    /// Version de départ de la nouvelle époque.
    pub base_version: VersionId,
    /// Numéro de l'opération qui l'a décidé.
    pub op_seq: u64,
    /// Heure (secondes Unix, horloge du proposant) à laquelle la décision a été prise.
    pub at: u64,
}

/// État d'un groupe, obtenu en rejouant la chaîne d'opérations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupState {
    pub id: GroupId,
    pub name: String,
    pub pack: PackPin,
    #[serde(with = "hex_bytes")]
    pub creator: PeerKey,
    #[serde(with = "hex_key_set")]
    pub members: BTreeSet<PeerKey>,
    pub governance: Governance,
    pub epoch: u64,
    /// Base de l'époque courante (`None` tant qu'aucun `ContinueWithout` n'a eu lieu).
    pub base_version: Option<VersionId>,
    /// Numéro de la dernière opération appliquée.
    pub op_seq: u64,
    /// Empreinte de la dernière opération appliquée (`prev` de la suivante).
    #[serde(with = "hex_bytes")]
    pub head: OpHash,
    /// Un élément par `ContinueWithout`, dans l'ordre (l'époque `n` est `continuations[n - 1]`).
    pub continuations: Vec<Continuation>,
}

impl GroupState {
    /// État initial issu d'une opération `Create` valide (signature comprise).
    pub fn from_create(signed: &SignedOp) -> Result<Self, ModelError> {
        if signed.op_seq != 1 {
            return Err(ModelError::BadSeq { expected: 1, got: signed.op_seq });
        }
        if signed.prev != GENESIS_PREV {
            return Err(ModelError::BrokenChain);
        }
        let GroupOp::Create { id, name, pack, members } = &signed.op else {
            return Err(ModelError::FirstMustBeCreate);
        };
        check_create(&signed.op)?;
        if signed.sigs.len() != 1 {
            return Err(ModelError::BadCreateSigners);
        }
        let body = canonical_body(signed.op_seq, &signed.prev, &signed.op);
        let signers = verify_signatures(&body, &signed.sigs)?;
        let creator = signed.sigs[0].0;
        debug_assert!(signers.contains(&creator));
        let mut all = members.clone();
        all.insert(creator);
        Ok(Self {
            id: *id,
            name: name.clone(),
            pack: pack.clone(),
            creator,
            members: all,
            governance: Governance::Creator,
            epoch: 0,
            base_version: None,
            op_seq: 1,
            head: signed.hash(),
            continuations: Vec::new(),
        })
    }

    /// Le créateur a-t-il été écarté par un `ContinueWithout` décidé il y a plus de 30 jours à l'heure `at` ?
    pub fn creator_dormant(&self, at: u64) -> bool {
        self.continuations.iter().any(|c| c.absent == self.creator && at >= c.at.saturating_add(DORMANCY_SECS))
    }

    pub fn is_member(&self, key: &PeerKey) -> bool {
        self.members.contains(key)
    }

    /// Numéro que doit porter la prochaine opération.
    pub fn next_op_seq(&self) -> u64 {
        self.op_seq + 1
    }

    /// Base de l'époque `epoch` (`None` pour l'époque 0 ou une époque inconnue).
    pub fn base_for_epoch(&self, epoch: u64) -> Option<VersionId> {
        let idx = usize::try_from(epoch.checked_sub(1)?).ok()?;
        self.continuations.get(idx).map(|c| c.base_version)
    }

    /// Nombre de signatures de membres éligibles qu'il faut pour `op`.
    pub fn votes_needed(&self, op: &GroupOp) -> usize {
        match op {
            GroupOp::Create { .. } | GroupOp::Leave => 1,
            GroupOp::ContinueWithout { absent, .. } => {
                let others = self.members.len() - usize::from(self.members.contains(absent));
                others / 2 + 1
            }
            // Le créateur seul, ou la majorité stricte des autres membres (voir `check_authorization`).
            GroupOp::SetGovernance { .. } => 1,
            _ => match self.governance {
                Governance::Creator => 1,
                Governance::Majority => self.members.len() / 2 + 1,
            },
        }
    }
}
