use std::collections::BTreeSet;
use std::fs;

use super::{
    unix_now, Group, GroupKey, GroupStore, StoreError, MAX_PROPOSALS, MAX_PROPOSE_PER_HOUR, PROPOSAL_TTL_SECS,
};
use crate::hearth::model::{testutil, GroupId, GroupOp, HearthSigner, Proposal, SignedOp};
use crate::hearth::version::{SignedVersion, VersionHeader, VersionId, VersionKind};
use crate::presence::PeerKey;

mod groups;
mod proposals;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn create_op(owner: &ed25519_dalek::SigningKey, others: &[PeerKey]) -> SignedOp {
    let set: BTreeSet<PeerKey> = others.iter().copied().collect();
    SignedOp::create(owner, GroupId::random(), "Les copains", testutil::pack(), &set).unwrap()
}

fn version(
    signer: &ed25519_dalek::SigningKey,
    group: GroupId,
    number: u64,
    parent: Option<VersionId>,
    epoch: u64,
    tag: u8,
) -> SignedVersion {
    let header = VersionHeader {
        group_id: group,
        number,
        parent,
        epoch,
        author: signer.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 1_700_000_000 + number,
        played_secs: 60,
        kind: VersionKind::Session,
        collection: [tag; 32],
        total_size: 10,
    };
    SignedVersion::sign(signer, header).unwrap()
}
