//! Messages du protocole : requêtes, réponses, statut et pages.

use serde::{Deserialize, Serialize};

use crate::hearth::lease::{Claim, ClaimConflict, Lease, LeaseId, ReleaseReason};
use crate::hearth::model::{hex_bytes, GroupId, OpHash, Proposal, Sig, SignedOp};
use crate::hearth::store::GroupKey;
use crate::hearth::version::{SignedVersion, VersionId};

/// Requête.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// `heads` : les têtes du graphe d'en-têtes (elles servent à rattraper les en-têtes manquants). `complete_heads` :
    /// les versions dont l'émetteur a **le contenu en entier**, seules à annoncer comme « ma version » (une version dont
    /// personne n'a le contenu ne doit pas faire croire à un membre à jour). Absent chez un nœud plus ancien : on se
    /// rabat alors sur `heads`.
    Hello {
        group_id: GroupId,
        op_seq: u64,
        heads: Vec<VersionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        complete_heads: Option<Vec<VersionId>>,
    },
    GetOps {
        group_id: GroupId,
        after: u64,
    },
    GetVersions {
        group_id: GroupId,
        after_number: u64,
    },
    Lease {
        lease: Lease,
    },
    /// Première phase de la prise du bail : « je veux héberger ». Réponse `ClaimAck` ou `ClaimConflict`.
    LeaseClaim {
        claim: Claim,
    },
    /// Fin de partie : le `lease_id` et le dernier `seq` annoncés (pierre tombale chez le récepteur), la raison, et la
    /// version publiée s'il y en a une.
    LeaseRelease {
        group_id: GroupId,
        #[serde(with = "hex_bytes")]
        lease_id: LeaseId,
        last_seq: u64,
        reason: ReleaseReason,
        version: Option<VersionId>,
    },
    GroupInvite {
        ops: Vec<SignedOp>,
        total_ops: u64,
        group_key: GroupKey,
    },
    Propose {
        group_id: GroupId,
        proposal: Proposal,
    },
    Vote {
        group_id: GroupId,
        #[serde(with = "hex_bytes")]
        proposal_id: OpHash,
        sig: Sig,
    },
    OfferVersion {
        version: SignedVersion,
    },
    HaveVersion {
        group_id: GroupId,
        version: VersionId,
    },
}

/// Réponse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Status {
        op_seq: u64,
        heads: Vec<VersionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        complete_heads: Option<Vec<VersionId>>,
        lease: Option<Lease>,
    },
    Ops {
        ops: Vec<SignedOp>,
        more: bool,
    },
    Versions {
        versions: Vec<SignedVersion>,
        more: bool,
    },
    Ack,
    ClaimAck,
    ClaimConflict {
        conflict: ClaimConflict,
    },
    Have {
        complete: bool,
    },
    Rejected {
        reason: String,
    },
}

/// État d'un membre, réponse à `Hello`.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub op_seq: u64,
    pub heads: Vec<VersionId>,
    /// Versions dont le membre a le contenu en entier ; `None` chez un nœud plus ancien qui ne le dit pas.
    pub complete_heads: Option<Vec<VersionId>>,
    pub lease: Option<Lease>,
}

impl Status {
    /// Les versions que le membre dit pouvoir servir : ses têtes complètes, ou à défaut (nœud ancien) toutes ses têtes.
    pub fn announced(&self) -> &[VersionId] {
        self.complete_heads.as_deref().unwrap_or(&self.heads)
    }
}

/// Une page d'opérations ou de versions.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// D'autres éléments suivent : redemander à partir du dernier reçu.
    pub more: bool,
}
