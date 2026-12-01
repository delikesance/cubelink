//! Côté client : connexion à un membre et appels du protocole.

use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointAddr};
use thiserror::Error;
use tokio::time::timeout;

use crate::hearth::lease::{Claim, ClaimReply, Lease, LeaseId, ReleaseReason};
use crate::hearth::model::{GroupId, OpHash, Proposal, Sig, SignedOp, MAX_OPS};
use crate::hearth::store::GroupKey;
use crate::hearth::version::{SignedVersion, VersionId};
use crate::presence::PeerKey;

use super::{
    Page, Request, Response, Status, CONNECT_TIMEOUT, HEARTH_ALPN, INVITE_TIMEOUT, IO_TIMEOUT, MAX_HEADS,
    MAX_MESSAGE_BYTES, MAX_PAGE_ITEMS, MAX_REASON_CHARS,
};
/// Erreurs côté client (messages affichables).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NetError {
    #[error("le membre est injoignable")]
    Unreachable,
    #[error("délai dépassé")]
    Timeout,
    #[error("le pair n'a pas répondu (demande refusée ou connexion coupée)")]
    NoReply,
    #[error("demande rejetée : {0}")]
    Rejected(String),
    #[error("réponse invalide : {0}")]
    Protocol(String),
    #[error("message trop gros")]
    TooLarge,
}

/// Connexion cliente vers un membre : plusieurs requêtes successives (un flux chacune).
pub struct HearthConn {
    conn: Connection,
}

impl Drop for HearthConn {
    fn drop(&mut self) {
        self.conn.close(0u32.into(), b"");
    }
}

impl HearthConn {
    /// Ouvre une connexion vers `addr` (délai de [`CONNECT_TIMEOUT`]).
    pub async fn connect(endpoint: &Endpoint, addr: impl Into<EndpointAddr>) -> Result<Self, NetError> {
        let conn = timeout(CONNECT_TIMEOUT, endpoint.connect(addr.into(), HEARTH_ALPN))
            .await
            .map_err(|_| NetError::Unreachable)?
            .map_err(|_| NetError::Unreachable)?;
        Ok(Self { conn })
    }

    /// Clé du pair joint.
    pub fn remote(&self) -> PeerKey {
        *self.conn.remote_id().as_bytes()
    }

    async fn call(&self, req: &Request, limit: Duration) -> Result<Response, NetError> {
        let body = serde_json::to_vec(req).map_err(|e| NetError::Protocol(e.to_string()))?;
        if body.len() > MAX_MESSAGE_BYTES {
            return Err(NetError::TooLarge);
        }
        let work = async {
            let (mut send, mut recv) = self.conn.open_bi().await.map_err(|_| NetError::Unreachable)?;
            send.write_all(&body).await.map_err(|_| NetError::NoReply)?;
            send.finish().map_err(|_| NetError::NoReply)?;
            recv.read_to_end(MAX_MESSAGE_BYTES).await.map_err(|_| NetError::NoReply)
        };
        let bytes = timeout(limit, work).await.map_err(|_| NetError::Timeout)??;
        let resp: Response =
            serde_json::from_slice(&bytes).map_err(|_| NetError::Protocol("réponse illisible".into()))?;
        match resp {
            Response::Rejected { reason } => {
                Err(NetError::Rejected(reason.chars().filter(|c| !c.is_control()).take(MAX_REASON_CHARS).collect()))
            }
            r => Ok(r),
        }
    }

    async fn call_ack(&self, req: &Request) -> Result<(), NetError> {
        match self.call(req, IO_TIMEOUT).await? {
            Response::Ack => Ok(()),
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }

    /// `Hello` : état du membre (au plus [`MAX_HEADS`] têtes sont envoyées).
    pub async fn hello(&self, group: &GroupId, op_seq: u64, heads: &[VersionId]) -> Result<Status, NetError> {
        self.hello_with(group, op_seq, heads, None).await
    }

    /// `Hello` qui annonce aussi les versions dont on a le contenu en entier (`complete_heads`).
    pub async fn hello_with(
        &self,
        group: &GroupId,
        op_seq: u64,
        heads: &[VersionId],
        complete_heads: Option<&[VersionId]>,
    ) -> Result<Status, NetError> {
        let heads = heads.iter().take(MAX_HEADS).copied().collect();
        let complete_heads = complete_heads.map(|c| c.iter().take(MAX_HEADS).copied().collect());
        match self.call(&Request::Hello { group_id: *group, op_seq, heads, complete_heads }, IO_TIMEOUT).await? {
            Response::Status { op_seq, heads, complete_heads, lease }
                if heads.len() <= MAX_HEADS && complete_heads.as_ref().is_none_or(|c| c.len() <= MAX_HEADS) =>
            {
                Ok(Status { op_seq, heads, complete_heads, lease })
            }
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }

    /// Une page d'opérations de numéro supérieur à `after` (numéros consécutifs vérifiés).
    pub async fn get_ops(&self, group: &GroupId, after: u64) -> Result<Page<SignedOp>, NetError> {
        match self.call(&Request::GetOps { group_id: *group, after }, IO_TIMEOUT).await? {
            Response::Ops { ops, more } if ops.len() <= MAX_PAGE_ITEMS => {
                let mut expect = after.saturating_add(1);
                for op in &ops {
                    if op.op_seq != expect {
                        return Err(NetError::Protocol("opérations hors séquence".into()));
                    }
                    expect = expect.saturating_add(1);
                }
                Ok(Page { items: ops, more })
            }
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }

    /// Une page d'en-têtes de numéro supérieur à `after_number` (validité vérifiée par `Group::add_versions`).
    pub async fn get_versions(&self, group: &GroupId, after_number: u64) -> Result<Page<SignedVersion>, NetError> {
        match self.call(&Request::GetVersions { group_id: *group, after_number }, IO_TIMEOUT).await? {
            Response::Versions { versions, more }
                if versions.len() <= MAX_PAGE_ITEMS && versions.iter().all(|v| v.header.number > after_number) =>
            {
                Ok(Page { items: versions, more })
            }
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }

    /// Toutes les opérations après `after`, page après page (au plus `MAX_OPS` au total).
    pub async fn fetch_ops(&self, group: &GroupId, after: u64) -> Result<Vec<SignedOp>, NetError> {
        let mut all: Vec<SignedOp> = Vec::new();
        let mut last = after;
        loop {
            let page = self.get_ops(group, last).await?;
            let Some(tail) = page.items.last().map(|o| o.op_seq) else { return Ok(all) };
            last = tail;
            all.extend(page.items);
            if !page.more {
                return Ok(all);
            }
            if all.len() > MAX_OPS {
                return Err(NetError::Protocol("chaîne trop longue".into()));
            }
        }
    }

    /// Toutes les versions de numéro supérieur à `after_number`, page après page (au plus
    /// `crate::hearth::version::MAX_VERSIONS`). Une page pleine d'un seul numéro (fourche énorme) arrête la boucle.
    pub async fn fetch_versions(&self, group: &GroupId, after_number: u64) -> Result<Vec<SignedVersion>, NetError> {
        let mut all: Vec<SignedVersion> = Vec::new();
        let mut last = after_number;
        loop {
            let page = self.get_versions(group, last).await?;
            let Some(tail) = page.items.iter().map(|v| v.header.number).max() else { return Ok(all) };
            all.extend(page.items);
            if !page.more {
                return Ok(all);
            }
            if tail <= last || all.len() > crate::hearth::version::MAX_VERSIONS {
                return Err(NetError::Protocol("pagination bloquée".into()));
            }
            last = tail;
        }
    }

    /// Comme [`Self::fetch_versions`], mais jusqu'aux têtes `wanted` : le seuil `after_number` vient de NOS numéros, or une
    /// branche courte et basse (n° 31 à 33 pendant que le groupe est à la n° 50) a des numéros sous ce seuil et ne serait
    /// jamais servie. Si, une fois le lot reçu, une tête voulue ne remonte toujours pas à une version qu'on connaît
    /// (`known`), on redemande tous les en-têtes depuis 0 (borné par `MAX_VERSIONS`) : c'est le « on remonte les
    /// parents jusqu'à un ancêtre connu » de `hearth-et-si`, sans nouveau message réseau (un ancien pair répond pareil).
    /// `full` à `false` : pas de repli (déjà tenté pour ces têtes). Si le repli échoue, le premier lot est rendu.
    pub async fn fetch_versions_reaching(
        &self,
        group: &GroupId,
        after_number: u64,
        wanted: &[VersionId],
        known: impl Fn(&VersionId) -> bool + Sync,
        full: bool,
    ) -> Result<Vec<SignedVersion>, NetError> {
        let batch = self.fetch_versions(group, after_number).await?;
        if !full || after_number == 0 || unresolved_heads(&known, &batch, wanted).is_empty() {
            return Ok(batch);
        }
        Ok(self.fetch_versions(group, 0).await.unwrap_or(batch))
    }

    /// Annonce ou renouvelle le bail.
    pub async fn send_lease(&self, lease: &Lease) -> Result<(), NetError> {
        self.call_ack(&Request::Lease { lease: lease.clone() }).await
    }

    /// Première phase de la prise du bail, avec le délai [`CLAIM_TIMEOUT`](crate::hearth::lease::CLAIM_TIMEOUT).
    pub async fn claim_lease(&self, claim: &Claim) -> Result<ClaimReply, NetError> {
        match self.call(&Request::LeaseClaim { claim: claim.clone() }, crate::hearth::lease::CLAIM_TIMEOUT).await? {
            Response::ClaimAck => Ok(ClaimReply::Ack),
            Response::ClaimConflict { conflict } => Ok(ClaimReply::Conflict(conflict)),
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }

    /// Fin de partie : `lease_id` et dernier `seq` de cette partie, raison, version publiée s'il y en a une.
    pub async fn release_lease(
        &self,
        group: &GroupId,
        lease_id: LeaseId,
        last_seq: u64,
        reason: ReleaseReason,
        version: Option<VersionId>,
    ) -> Result<(), NetError> {
        self.call_ack(&Request::LeaseRelease { group_id: *group, lease_id, last_seq, reason, version }).await
    }

    /// Invite le pair (un ami) dans le groupe. La chaîne qui ne tient pas dans un message est envoyée en préfixe :
    /// l'invité rattrape la suite par `GetOps` (voir l'en-tête du module).
    pub async fn send_invite(&self, ops: &[SignedOp], key: &GroupKey) -> Result<(), NetError> {
        if ops.is_empty() || ops.len() > MAX_OPS {
            return Err(NetError::Protocol("chaîne d'opérations invalide".into()));
        }
        // Plus grand préfixe dont le message tient dans la limite.
        let envelope = serde_json::to_vec(&Request::GroupInvite {
            ops: Vec::new(),
            total_ops: ops.len() as u64,
            group_key: key.clone(),
        })
        .map_err(|e| NetError::Protocol(e.to_string()))?
        .len();
        let mut used = envelope;
        let mut take = 0usize;
        for op in ops {
            let n = serde_json::to_vec(op).map_err(|e| NetError::Protocol(e.to_string()))?.len() + 1;
            if used + n > MAX_MESSAGE_BYTES {
                break;
            }
            used += n;
            take += 1;
        }
        if take == 0 {
            return Err(NetError::TooLarge);
        }
        let req =
            Request::GroupInvite { ops: ops[..take].to_vec(), total_ops: ops.len() as u64, group_key: key.clone() };
        match self.call(&req, INVITE_TIMEOUT + IO_TIMEOUT).await? {
            Response::Ack => Ok(()),
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }

    /// Soumet une proposition.
    pub async fn propose(&self, group: &GroupId, proposal: &Proposal) -> Result<(), NetError> {
        self.call_ack(&Request::Propose { group_id: *group, proposal: proposal.clone() }).await
    }

    /// Envoie notre vote (la signature de `Proposal::sign`).
    pub async fn vote(&self, group: &GroupId, proposal_id: OpHash, sig: Sig) -> Result<(), NetError> {
        self.call_ack(&Request::Vote { group_id: *group, proposal_id, sig }).await
    }

    /// « Une version existe » : le membre ingère l'en-tête et rapatrie les blobs de son côté.
    pub async fn offer_version(&self, version: &SignedVersion) -> Result<(), NetError> {
        self.call_ack(&Request::OfferVersion { version: version.clone() }).await
    }

    /// Le membre a-t-il l'en-tête et tout le contenu de cette version ?
    pub async fn have_version(&self, group: &GroupId, version: &VersionId) -> Result<bool, NetError> {
        match self.call(&Request::HaveVersion { group_id: *group, version: *version }, IO_TIMEOUT).await? {
            Response::Have { complete } => Ok(complete),
            _ => Err(NetError::Protocol("réponse inattendue".into())),
        }
    }
}

/// Parmi `wanted`, les têtes qui ne remontent pas à une version connue (`known`) en suivant les parents dans `batch` :
/// les insérer telles quelles échouerait (parent inconnu) ou ne les trouverait pas du tout.
pub fn unresolved_heads(
    known: &dyn Fn(&VersionId) -> bool,
    batch: &[SignedVersion],
    wanted: &[VersionId],
) -> Vec<VersionId> {
    let by_id: std::collections::HashMap<VersionId, &SignedVersion> = batch.iter().map(|v| (v.id(), v)).collect();
    let resolves = |head: &VersionId| {
        let mut cur = Some(*head);
        // Les identifiants sont des empreintes (pas de cycle) ; la borne protège d'un lot absurde.
        for _ in 0..=by_id.len() {
            let Some(id) = cur else { return true };
            if known(&id) {
                return true;
            }
            match by_id.get(&id) {
                Some(v) => cur = v.header.parent,
                None => return false,
            }
        }
        false
    };
    wanted.iter().filter(|h| !resolves(h)).copied().collect()
}
