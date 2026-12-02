use super::testutil::*;
use std::collections::BTreeSet;

use super::{
    canonical_body, replay, sign_domain, Governance, GroupId, GroupOp, GroupState, HearthSigner, ModelError, Proposal,
    Sig, SignedOp, DORMANCY_SECS, GENESIS_PREV, MAX_MEMBERS, MAX_OPS, MIN_ABSENCE_SECS, OP_DOMAIN,
};
use crate::hearth::version::VersionId;
use crate::identity::Identity;
use crate::presence::PeerKey;
use proptest::prelude::*;

mod chain;
mod ops;

fn pk(seed: u8) -> PeerKey {
    key(seed).peer_key()
}

fn chain_start(seeds: &[u8]) -> (Vec<SignedOp>, GroupState) {
    let creator = key(seeds[0]);
    let others: BTreeSet<PeerKey> = seeds[1..].iter().map(|s| pk(*s)).collect();
    let op = SignedOp::create(&creator, GroupId([7; 16]), "Les copains", pack(), &others).unwrap();
    let state = GroupState::from_create(&op).unwrap();
    (vec![op], state)
}

fn push(ops: &mut Vec<SignedOp>, state: &mut GroupState, signed: SignedOp) {
    state.apply(&signed).unwrap();
    ops.push(signed);
}

fn vid(n: u8) -> VersionId {
    VersionId([n; 32])
}

/// Instant de référence des tests (secondes Unix) et `ContinueWithout` décidé 7 jours après le dernier signe de vie.
const T0: u64 = 1_700_000_000;

fn cw(absent: PeerKey, base: VersionId) -> GroupOp {
    GroupOp::ContinueWithout { absent, base_version: base, absent_since: T0, at: T0 + MIN_ABSENCE_SECS }
}

/// Applique `op` signée par les clés `signers` (graines).
fn run(ops: &mut Vec<SignedOp>, st: &mut GroupState, op: GroupOp, signers: &[u8]) -> Result<(), ModelError> {
    let mut p = Proposal::new(st, op)?;
    for s in signers {
        p.vote(st, &key(*s))?;
    }
    let signed = p.into_signed(st)?;
    st.apply(&signed)?;
    ops.push(signed);
    Ok(())
}

impl SignedOp {
    fn sign_with(&self, signer: &dyn HearthSigner) -> Sig {
        sign_domain(signer, OP_DOMAIN, &canonical_body(self.op_seq, &self.prev, &self.op))
    }
}
