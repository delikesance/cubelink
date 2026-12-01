//! Traitement des requêtes reçues : une fonction par type de message.

use iroh::EndpointAddr;

use crate::hearth::lease::{Claim, ClaimReply, Lease, LeaseId, ReleaseReason};
use crate::hearth::model::{GroupId, OpHash, Proposal, Sig};
use crate::hearth::version::{SignedVersion, VersionId};
use crate::presence::PeerKey;

use super::handler::{rejected, Served};
use super::paging::{page_ops, page_versions};
use super::{HearthHandler, Request, Response, MAX_HEADS, MAX_PAGE_ITEMS};

impl HearthHandler {
    /// Aiguille une requête vers son traitement.
    pub(super) async fn handle(&self, from: PeerKey, addr: &EndpointAddr, req: Request) -> Served {
        match req {
            Request::GroupInvite { ops, total_ops, group_key } => {
                self.handle_invite(from, addr, ops, total_ops, group_key).await
            }
            Request::Hello { group_id, op_seq, heads, complete_heads } => {
                self.serve_hello(from, group_id, op_seq, heads, complete_heads)
            }
            Request::GetOps { group_id, after } => self.serve_get_ops(from, group_id, after),
            Request::GetVersions { group_id, after_number } => self.serve_get_versions(from, group_id, after_number),
            Request::Lease { lease } => self.serve_lease(from, lease),
            Request::LeaseClaim { claim } => self.serve_lease_claim(from, claim),
            Request::LeaseRelease { group_id, lease_id, last_seq, reason, version } => {
                self.serve_lease_release(from, group_id, lease_id, last_seq, reason, version)
            }
            Request::Propose { group_id, proposal } => self.serve_propose(from, group_id, proposal),
            Request::Vote { group_id, proposal_id, sig } => self.serve_vote(from, group_id, proposal_id, sig),
            Request::OfferVersion { version } => self.serve_offer_version(from, version),
            Request::HaveVersion { group_id, version } => self.serve_have_version(from, group_id, version),
        }
    }

    fn serve_hello(
        &self,
        from: PeerKey,
        group_id: GroupId,
        op_seq: u64,
        heads: Vec<VersionId>,
        complete_heads: Option<Vec<VersionId>>,
    ) -> Served {
        let d = &self.inner.delegate;
        let Some(state) = self.member_state(&group_id, &from) else { return Served::Deny };
        if heads.len() > MAX_HEADS || complete_heads.as_ref().is_some_and(|c| c.len() > MAX_HEADS) {
            return rejected("trop de têtes");
        }
        d.on_status(from, &group_id, op_seq, &heads, complete_heads.as_deref());
        let mut mine = d.heads(&group_id);
        mine.truncate(MAX_HEADS);
        let mut complete = d.complete_heads(&group_id);
        complete.truncate(MAX_HEADS);
        Served::Reply(Response::Status {
            op_seq: state.op_seq,
            heads: mine,
            complete_heads: Some(complete),
            lease: d.lease(&group_id),
        })
    }

    fn serve_get_ops(&self, from: PeerKey, group_id: GroupId, after: u64) -> Served {
        let d = &self.inner.delegate;
        if self.member_state(&group_id, &from).is_none() {
            return Served::Deny;
        }
        let (ops, more) = page_ops(d.ops_after(&group_id, after, MAX_PAGE_ITEMS + 1));
        Served::Reply(Response::Ops { ops, more })
    }

    fn serve_get_versions(&self, from: PeerKey, group_id: GroupId, after_number: u64) -> Served {
        let d = &self.inner.delegate;
        if self.member_state(&group_id, &from).is_none() {
            return Served::Deny;
        }
        let (versions, more) = page_versions(d.versions_after(&group_id, after_number, MAX_PAGE_ITEMS + 1));
        Served::Reply(Response::Versions { versions, more })
    }

    fn serve_lease(&self, from: PeerKey, lease: Lease) -> Served {
        let d = &self.inner.delegate;
        let Some(state) = self.member_state(&lease.group_id, &from) else { return Served::Deny };
        if let Err(e) = lease.check_received(&state, &from) {
            return rejected(e);
        }
        d.on_lease(from, lease);
        Served::Reply(Response::Ack)
    }

    fn serve_lease_claim(&self, from: PeerKey, claim: Claim) -> Served {
        let d = &self.inner.delegate;
        let Some(state) = self.member_state(&claim.group_id, &from) else { return Served::Deny };
        if claim.holder != from || claim.device_id != from {
            return rejected("le claim n'est pas annoncé par son titulaire");
        }
        if claim.epoch != state.epoch {
            return rejected("le claim n'est pas de l'époque courante du groupe");
        }
        match d.on_claim(from, claim) {
            Ok(ClaimReply::Ack) => Served::Reply(Response::ClaimAck),
            Ok(ClaimReply::Conflict(conflict)) => Served::Reply(Response::ClaimConflict { conflict }),
            Err(e) => rejected(e),
        }
    }

    fn serve_lease_release(
        &self,
        from: PeerKey,
        group_id: GroupId,
        lease_id: LeaseId,
        last_seq: u64,
        reason: ReleaseReason,
        version: Option<VersionId>,
    ) -> Served {
        let d = &self.inner.delegate;
        if self.member_state(&group_id, &from).is_none() {
            return Served::Deny;
        }
        d.on_lease_release(from, &group_id, lease_id, last_seq, reason, version);
        Served::Reply(Response::Ack)
    }

    fn serve_propose(&self, from: PeerKey, group_id: GroupId, proposal: Proposal) -> Served {
        let d = &self.inner.delegate;
        let Some(state) = self.member_state(&group_id, &from) else { return Served::Deny };
        if let Err(e) = proposal.validate(&state) {
            return rejected(e);
        }
        match d.on_proposal(from, &group_id, proposal) {
            Ok(()) => Served::Reply(Response::Ack),
            Err(e) => rejected(e),
        }
    }

    fn serve_vote(&self, from: PeerKey, group_id: GroupId, proposal_id: OpHash, sig: Sig) -> Served {
        let d = &self.inner.delegate;
        if self.member_state(&group_id, &from).is_none() {
            return Served::Deny;
        }
        match d.on_vote(from, &group_id, proposal_id, sig) {
            Ok(()) => Served::Reply(Response::Ack),
            Err(e) => rejected(e),
        }
    }

    fn serve_offer_version(&self, from: PeerKey, version: SignedVersion) -> Served {
        let d = &self.inner.delegate;
        let group = version.header.group_id;
        if self.member_state(&group, &from).is_none() {
            return Served::Deny;
        }
        if version.header.validate().is_err() || !version.verify() {
            return rejected("version invalide");
        }
        // L'auteur peut être un ancien membre dont un membre a repris la lignée : le délégué tranche
        // (voir `Group::add_versions`).
        match d.on_version_offer(from, version) {
            Ok(()) => Served::Reply(Response::Ack),
            Err(e) => rejected(e),
        }
    }

    fn serve_have_version(&self, from: PeerKey, group_id: GroupId, version: VersionId) -> Served {
        let d = &self.inner.delegate;
        if self.member_state(&group_id, &from).is_none() {
            return Served::Deny;
        }
        if d.have_version(&group_id, &version) {
            return Served::Reply(Response::Have { complete: true });
        }
        // Pas complète et refusée : réponse explicite (ajout sans nouveau message, un ancien émetteur y voit
        // un rejet ordinaire et réessaie comme avant).
        if let Some(code) = d.refused_version(&group_id, &version) {
            return rejected(format!("{}{code}", crate::hearth::outbox::REFUSED_PREFIX));
        }
        Served::Reply(Response::Have { complete: false })
    }
}
