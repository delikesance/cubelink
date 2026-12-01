use super::super::model::{testutil, HearthSigner};
use super::super::version::VersionHeader;
use std::collections::BTreeSet;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;

use super::{DrainReport, Outbox, OutboxEntry, OutboxError, PushError, Replica, ReplicaKind};
use crate::hearth::model::GroupId;
use crate::hearth::version::{SignedVersion, VersionId, VersionKind};
use crate::util::lock;
use std::sync::atomic::{AtomicUsize, Ordering};

mod basic;
mod lineage;
mod quorum;

fn version(group: GroupId, number: u64, tag: u8) -> SignedVersion {
    let k = testutil::key(1);
    let header = VersionHeader {
        group_id: group,
        number,
        parent: if number == 1 { None } else { Some(VersionId([tag; 32])) },
        epoch: 0,
        author: k.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 100 + number,
        played_secs: 5,
        kind: VersionKind::Checkpoint,
        collection: [tag; 32],
        total_size: 9,
    };
    SignedVersion::sign(&k, header).unwrap()
}

struct Fake {
    id: &'static str,
    kind: ReplicaKind,
    groups: Vec<GroupId>,
    fail: bool,
    calls: AtomicUsize,
}

impl Fake {
    fn new(id: &'static str, kind: ReplicaKind, groups: Vec<GroupId>, fail: bool) -> Arc<Self> {
        Arc::new(Self { id, kind, groups, fail, calls: AtomicUsize::new(0) })
    }
}

impl Replica for Fake {
    fn id(&self) -> String {
        self.id.into()
    }
    fn kind(&self) -> ReplicaKind {
        self.kind
    }
    fn serves(&self, g: &GroupId) -> bool {
        self.groups.contains(g)
    }
    fn push<'a>(&'a self, _e: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err(PushError::new("hors ligne\nbizarre"))
            } else {
                Ok(())
            }
        })
    }
}

fn as_dyn(r: &Arc<Fake>) -> Arc<dyn Replica> {
    r.clone()
}

// --- #99 : quorum, cibles indépendantes, refus, regroupement -------------------------------------------

/// Une version d'une chaîne réelle (le parent est l'identifiant du parent donné).
fn chain(group: GroupId, number: u64, parent: Option<&SignedVersion>, kind: VersionKind) -> SignedVersion {
    let k = testutil::key(1);
    let header = VersionHeader {
        group_id: group,
        number,
        parent: parent.map(SignedVersion::id),
        epoch: 0,
        author: k.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 100 + number,
        played_secs: 5,
        kind,
        collection: [number as u8; 32],
        total_size: 9,
    };
    SignedVersion::sign(&k, header).unwrap()
}

#[derive(Clone, Copy)]
enum Behavior {
    Ok,
    Fail,
    Refuse,
    /// Ne rend jamais la main (membre en panne ou très lent).
    Hang,
}

struct Scripted {
    id: &'static str,
    group: GroupId,
    behavior: Mutex<Behavior>,
    calls: AtomicUsize,
}

impl Scripted {
    fn new(id: &'static str, group: GroupId, behavior: Behavior) -> Arc<Self> {
        Arc::new(Self { id, group, behavior: Mutex::new(behavior), calls: AtomicUsize::new(0) })
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    fn dynr(self: &Arc<Self>) -> Arc<dyn Replica> {
        self.clone()
    }
}

impl Replica for Scripted {
    fn id(&self) -> String {
        self.id.into()
    }
    fn kind(&self) -> ReplicaKind {
        ReplicaKind::Member
    }
    fn serves(&self, g: &GroupId) -> bool {
        *g == self.group
    }
    fn push<'a>(&'a self, _e: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let b = *lock(&self.behavior);
            match b {
                Behavior::Ok => Ok(()),
                Behavior::Fail => Err(PushError::new("hors ligne")),
                Behavior::Refuse => Err(PushError::refused("oversize")),
                Behavior::Hang => std::future::pending().await,
            }
        })
    }
}

/// Un passage qui ne doit pas attendre le membre lent : sinon le test échoue au lieu de bloquer.
async fn quick(ob: &Outbox, reachable: &[Arc<dyn Replica>]) -> DrainReport {
    tokio::time::timeout(Duration::from_secs(5), ob.drain(reachable)).await.expect("le passage attend un membre lent")
}
