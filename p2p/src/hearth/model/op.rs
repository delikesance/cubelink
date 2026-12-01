//! Opérations de groupe et enveloppe signée.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    hex_bytes, hex_key_set, sig_list, sign_domain, text_ok, GroupId, HearthSigner, ModelError, OpHash, PackPin, Sig,
    GENESIS_PREV, MAX_MEMBERS, MAX_NAME_CHARS, OP_DOMAIN,
};
use crate::hearth::version::VersionId;
use crate::presence::PeerKey;

/// Opération sur un groupe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GroupOp {
    /// Crée le groupe. Signée par le créateur seul ; `members` : les membres autres que le créateur.
    Create {
        id: GroupId,
        name: String,
        pack: PackPin,
        #[serde(with = "hex_key_set")]
        members: BTreeSet<PeerKey>,
    },
    AddMember {
        #[serde(with = "hex_bytes")]
        key: PeerKey,
    },
    RemoveMember {
        #[serde(with = "hex_bytes")]
        key: PeerKey,
    },
    ContinueWithout {
        #[serde(with = "hex_bytes")]
        absent: PeerKey,
        base_version: VersionId,
        /// Dernier signe de vie de l'absent connu du proposant (secondes Unix).
        absent_since: u64,
        /// Heure de la décision (secondes Unix) : au moins `MIN_ABSENCE_SECS` après `absent_since`.
        at: u64,
    },
    PackUpdate {
        pack: PackPin,
    },
    /// Passe la gouvernance à la majorité. `at` : heure de la décision (secondes Unix).
    SetGovernance {
        at: u64,
    },
    Leave,
}

/// Corps signé d'une opération (voir l'encodage canonique en tête de module).
#[derive(Serialize)]
pub(super) struct BodyRef<'a> {
    op_seq: u64,
    #[serde(with = "hex_bytes")]
    prev: OpHash,
    op: &'a GroupOp,
}

/// Encodage canonique du corps d'une opération.
pub fn canonical_body(op_seq: u64, prev: &OpHash, op: &GroupOp) -> Vec<u8> {
    // Chaînes, entiers et énumérations sans clé non textuelle : la sérialisation ne peut pas échouer.
    serde_json::to_vec(&BodyRef { op_seq, prev: *prev, op }).expect("sérialisation JSON de types simples")
}

/// Empreinte d'une opération (BLAKE3 de l'encodage canonique du corps).
pub fn op_hash(op_seq: u64, prev: &OpHash, op: &GroupOp) -> OpHash {
    *blake3::hash(&canonical_body(op_seq, prev, op)).as_bytes()
}

/// Opération signée, prête à être rejouée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedOp {
    pub op_seq: u64,
    #[serde(with = "hex_bytes")]
    pub prev: OpHash,
    pub op: GroupOp,
    #[serde(with = "sig_list")]
    pub sigs: Vec<(PeerKey, Sig)>,
}

impl SignedOp {
    /// Empreinte de l'opération.
    pub fn hash(&self) -> OpHash {
        op_hash(self.op_seq, &self.prev, &self.op)
    }

    /// Opération `Create` signée par le créateur. `others` : les autres membres (le créateur est ajouté d'office).
    pub fn create(
        signer: &dyn HearthSigner,
        id: GroupId,
        name: &str,
        pack: PackPin,
        others: &BTreeSet<PeerKey>,
    ) -> Result<Self, ModelError> {
        let creator = signer.peer_key();
        let mut members = others.clone();
        members.remove(&creator);
        let op = GroupOp::Create { id, name: name.to_string(), pack, members };
        check_create(&op)?;
        let body = canonical_body(1, &GENESIS_PREV, &op);
        let sig = sign_domain(signer, OP_DOMAIN, &body);
        Ok(Self { op_seq: 1, prev: GENESIS_PREV, op, sigs: vec![(creator, sig)] })
    }
}

pub(super) fn check_create(op: &GroupOp) -> Result<(), ModelError> {
    let GroupOp::Create { name, pack, members, .. } = op else { return Err(ModelError::FirstMustBeCreate) };
    if !text_ok(name, MAX_NAME_CHARS) {
        return Err(ModelError::InvalidName);
    }
    pack.validate()?;
    // Le créateur s'ajoute : `members` ne doit donc pas dépasser `MAX_MEMBERS - 1`.
    if members.len() >= MAX_MEMBERS {
        return Err(ModelError::TooManyMembers);
    }
    Ok(())
}
