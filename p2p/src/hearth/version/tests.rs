use super::super::model::testutil::{group, key};
use super::super::model::{sign_domain, GroupId, GroupOp, GroupState, HearthSigner, Proposal};
use super::*;
use proptest::prelude::*;

mod forks;
mod graph;
mod header;
mod quota;

fn pk(seed: u8) -> PeerKey {
    key(seed).peer_key()
}

fn header(
    state: &GroupState,
    author: u8,
    number: u64,
    parent: Option<VersionId>,
    epoch: u64,
    tag: u8,
) -> VersionHeader {
    VersionHeader {
        group_id: state.id,
        number,
        parent,
        epoch,
        author: pk(author),
        pack_hash: "ab".repeat(32),
        created_at: 1_700_000_000 + u64::from(tag),
        played_secs: u64::from(tag),
        kind: VersionKind::Session,
        collection: [tag; 32],
        total_size: 1000 + u64::from(tag),
    }
}

fn signed(h: VersionHeader) -> SignedVersion {
    let seed = (1..=10u8).find(|s| pk(*s) == h.author).unwrap();
    SignedVersion::sign(&key(seed), h).unwrap()
}

fn ins(
    g: &mut VersionGraph,
    st: &GroupState,
    author: u8,
    number: u64,
    parent: Option<VersionId>,
    tag: u8,
) -> VersionId {
    let v = signed(header(st, author, number, parent, st.epoch, tag));
    let id = v.id();
    g.insert(st, v).unwrap();
    id
}

fn continued(st: &GroupState, absent: u8, base: VersionId, voters: &[u8]) -> GroupState {
    let mut p = Proposal::new(
        st,
        GroupOp::ContinueWithout {
            absent: pk(absent),
            base_version: base,
            absent_since: 1_000,
            at: 1_000 + crate::hearth::model::MIN_ABSENCE_SECS,
        },
    )
    .unwrap();
    for v in voters {
        p.vote(st, &key(*v)).unwrap();
    }
    let op = p.into_signed(st).unwrap();
    let mut next = st.clone();
    next.apply(&op).unwrap();
    next
}
