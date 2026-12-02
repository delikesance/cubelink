use super::super::model::testutil::{group, key};
use super::super::model::HearthSigner;
use super::super::version::{SignedVersion, VersionHeader, VersionKind};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{
    arbitrate, arbitrate_marked, claim_outcome, compare_bases, decide, decide_from, duel, fence_action, majority,
    Arbitration, BaseOrder, Claim, ClaimConflict, ClaimOutcome, ClaimReply, ConflictKind, DecideInput, Decision,
    FenceAction, FenceReason, FenceVerdict, HostFence, Lease, LeaseError, LeasePhase, LeaseTable, ManualClock,
    Observed, OnlineMember, ProbeRound, UncleanLease, CONFLICT_WAIT, LEASE_RENEW_INTERVAL, MAX_GROUPS,
    MAX_LEASE_TTL_SECS, MAX_TOMBSTONES, MAX_TOMBSTONES_PER_HOLDER,
};
use crate::hearth::model::{sign_domain, GroupId, GroupState};
use crate::hearth::version::{VersionGraph, VersionId, VersionPoint};
use crate::presence::PeerKey;

mod claim;
mod decision;
mod signature;
mod table;
use proptest::prelude::*;

fn pk(seed: u8) -> PeerKey {
    key(seed).peer_key()
}

fn lease(st: &GroupState, holder: u8, base: Option<(u8, u64)>) -> Lease {
    Lease::new(st.id, pk(holder), base.map(|(b, n)| (VersionId([b; 32]), n))).signed(&key(holder))
}

/// Le bail suivant de la même partie, signé de nouveau par son titulaire.
fn next(l: &Lease, holder: u8) -> Lease {
    l.renewed().signed(&key(holder))
}

fn obs(t: &mut LeaseTable, st: &GroupState, from: &PeerKey, l: Lease, now: Instant) -> Result<Observed, LeaseError> {
    t.observe(st, &VersionGraph::new(), from, l, now)
}

/// Une chaîne de `n` versions (numéros 1 à n) signées par le membre 2.
fn chain(st: &GroupState, n: u64) -> (VersionGraph, Vec<VersionId>) {
    let mut g = VersionGraph::new();
    let mut ids: Vec<VersionId> = Vec::new();
    for number in 1..=n {
        let h = VersionHeader {
            group_id: st.id,
            number,
            parent: ids.last().copied(),
            epoch: 0,
            author: pk(2),
            pack_hash: "ab".repeat(32),
            created_at: number,
            played_secs: 0,
            kind: VersionKind::Checkpoint,
            collection: [number as u8; 32],
            total_size: 1,
        };
        let v = SignedVersion::sign(&key(2), h).unwrap();
        ids.push(v.id());
        g.insert(st, v).unwrap();
    }
    (g, ids)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn input(me: u8) -> DecideInput {
    DecideInput {
        me: pk(me),
        my_latest: None,
        leases: vec![],
        unclean: vec![],
        online: vec![],
        unreachable: vec![],
        other_source: false,
        solo: false,
    }
}

fn pt(epoch: u64, number: u64) -> Option<VersionPoint> {
    Some(VersionPoint { epoch, number })
}

fn online(seed: u8, latest: Option<VersionPoint>) -> OnlineMember {
    OnlineMember { key: pk(seed), latest }
}
