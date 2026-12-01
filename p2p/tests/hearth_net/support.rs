//! Nœuds iroh réels (identité, groupes sur disque, protocole, blobs) et petits utilitaires des scénarios Hearth.

use core_lib::types::{Loader, LoaderSpec};
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use p2p_lib::hearth::lease::{Claim, ClaimReply, Lease, LeaseId, LeaseTable, ReleaseReason};
use p2p_lib::hearth::model::{GroupId, GroupOp, GroupState, HearthSigner, OpHash, PackPin, Proposal, Sig, SignedOp};
use p2p_lib::hearth::proto::{HearthConn, HearthDelegate, HearthHandler, HEARTH_ALPN, HEARTH_BLOBS_ALPN};
use p2p_lib::hearth::store::{Group, GroupKey, GroupStore};
use p2p_lib::hearth::sync::{FetchOptions, GroupMembers, WorldStore};
use p2p_lib::hearth::version::{SignedVersion, VersionHeader, VersionId, VersionKind};
use p2p_lib::identity::Identity;
use p2p_lib::presence::{FriendLookup, PeerKey};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) struct Delegate {
    pub(crate) store: GroupStore,
    pub(crate) groups: Mutex<HashMap<GroupId, Group>>,
    pub(crate) friends: Mutex<Vec<PeerKey>>,
    pub(crate) leases: Mutex<LeaseTable>,
    pub(crate) invites: Mutex<Vec<(PeerKey, GroupId)>>,
    pub(crate) complete: Arc<Mutex<HashSet<VersionId>>>,
    pub(crate) addrs: Mutex<HashMap<PeerKey, EndpointAddr>>,
    pub(crate) refuse_offers: AtomicBool,
    /// Versions refusées pour de bon (`refused_version`).
    pub(crate) refused: Mutex<HashSet<VersionId>>,
    pub(crate) world: OnceLock<WorldStore>,
    pub(crate) endpoint: OnceLock<Endpoint>,
}

impl GroupMembers for Delegate {
    fn is_member(&self, group: &GroupId, key: &PeerKey) -> bool {
        self.groups.lock().unwrap().get(group).is_some_and(|g| g.state().is_member(key))
    }
}

impl FriendLookup for Delegate {
    fn friend_keys(&self) -> Vec<PeerKey> {
        self.friends.lock().unwrap().clone()
    }
    fn is_friend(&self, key: &PeerKey) -> bool {
        self.friends.lock().unwrap().contains(key)
    }
}

impl HearthDelegate for Delegate {
    fn is_friend(&self, key: &PeerKey) -> bool {
        FriendLookup::is_friend(self, key)
    }
    fn group_state(&self, group: &GroupId) -> Option<GroupState> {
        self.groups.lock().unwrap().get(group).map(|g| g.state().clone())
    }
    fn ops_after(&self, group: &GroupId, after: u64, limit: usize) -> Vec<SignedOp> {
        self.groups.lock().unwrap().get(group).map(|g| g.ops_after(after, limit)).unwrap_or_default()
    }
    fn versions_after(&self, group: &GroupId, after_number: u64, limit: usize) -> Vec<SignedVersion> {
        self.groups.lock().unwrap().get(group).map(|g| g.versions_after(after_number, limit)).unwrap_or_default()
    }
    fn heads(&self, group: &GroupId) -> Vec<VersionId> {
        self.groups.lock().unwrap().get(group).map(Group::heads).unwrap_or_default()
    }
    fn lease(&self, group: &GroupId) -> Option<Lease> {
        // Un bail signé ne se modifie pas : il est relayé tel quel.
        self.leases.lock().unwrap().holder(group, Instant::now())
    }
    fn have_version(&self, _group: &GroupId, version: &VersionId) -> bool {
        self.complete.lock().unwrap().contains(version)
    }
    fn refused_version(&self, _group: &GroupId, version: &VersionId) -> Option<String> {
        self.refused.lock().unwrap().contains(version).then(|| "oversize".to_string())
    }
    fn on_lease(&self, from: PeerKey, lease: Lease) {
        let groups = self.groups.lock().unwrap();
        let g = groups.get(&lease.group_id).expect("groupe connu : le protocole l'a vérifié");
        self.leases.lock().unwrap().observe(g.state(), g.graph(), &from, lease, Instant::now()).expect("bail valide");
    }
    fn on_claim(&self, from: PeerKey, claim: Claim) -> Result<ClaimReply, String> {
        let groups = self.groups.lock().unwrap();
        let g = groups.get(&claim.group_id).expect("groupe connu : le protocole l'a vérifié");
        self.leases
            .lock()
            .unwrap()
            .claim(g.state(), g.graph(), &from, &claim, Instant::now())
            .map_err(|e| e.to_string())
    }
    fn on_lease_release(
        &self,
        from: PeerKey,
        group: &GroupId,
        lease_id: LeaseId,
        last_seq: u64,
        _reason: ReleaseReason,
        _version: Option<VersionId>,
    ) {
        self.leases.lock().unwrap().release_lease(group, &from, &lease_id, last_seq, Instant::now());
    }
    fn on_invite(&self, from: PeerKey, ops: Vec<SignedOp>, key: GroupKey) -> Result<(), String> {
        let mut groups = self.groups.lock().unwrap();
        let id = match &ops[0].op {
            GroupOp::Create { id, .. } => *id,
            _ => return Err("pas une création".into()),
        };
        if let Some(g) = groups.get_mut(&id) {
            g.append_ops(&ops).map_err(|e| e.to_string())?;
            g.set_key(key).map_err(|e| e.to_string())?;
        } else {
            let g = self.store.import(&ops, key).map_err(|e| e.to_string())?;
            groups.insert(id, g);
        }
        self.invites.lock().unwrap().push((from, id));
        Ok(())
    }
    fn on_proposal(&self, from: PeerKey, group: &GroupId, proposal: Proposal) -> Result<(), String> {
        let mut groups = self.groups.lock().unwrap();
        groups
            .get_mut(group)
            .ok_or("groupe inconnu")?
            .put_proposal(proposal, &from)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn on_vote(&self, from: PeerKey, group: &GroupId, proposal_id: OpHash, sig: Sig) -> Result<(), String> {
        let mut groups = self.groups.lock().unwrap();
        groups
            .get_mut(group)
            .ok_or("groupe inconnu")?
            .add_vote(&proposal_id, from, sig)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn on_version_offer(&self, from: PeerKey, version: SignedVersion) -> Result<(), String> {
        if self.refuse_offers.load(Ordering::SeqCst) {
            return Err("pas maintenant".into());
        }
        let group = version.header.group_id;
        let report = {
            let mut groups = self.groups.lock().unwrap();
            groups
                .get_mut(&group)
                .ok_or("groupe inconnu")?
                .add_versions(vec![version.clone()])
                .map_err(|e| e.to_string())?
        };
        if !report.rejected.is_empty() {
            return Err(report.rejected[0].1.clone());
        }
        let (world, endpoint) = (self.world.get().unwrap().clone(), self.endpoint.get().unwrap().clone());
        let addr = self.addrs.lock().unwrap().get(&from).cloned().ok_or("adresse inconnue")?;
        let id = version.id();
        let me = self.complete.clone();
        tokio::spawn(async move {
            let h = &version.header;
            let r = world
                .fetch(&endpoint, &h.group_id, &[addr], &h.collection, h.total_size, &FetchOptions::default())
                .await;
            if r.is_ok() {
                me.lock().unwrap().insert(id);
            }
        });
        Ok(())
    }
}

pub(crate) struct Node {
    pub(crate) _dir: tempfile::TempDir,
    pub(crate) ident: Arc<Identity>,
    pub(crate) key: PeerKey,
    pub(crate) ep: Endpoint,
    pub(crate) delegate: Arc<Delegate>,
    pub(crate) world: WorldStore,
    pub(crate) _router: Router,
}

impl Node {
    pub(crate) fn addr(&self) -> EndpointAddr {
        self.ep.addr()
    }
    pub(crate) fn befriend(&self, other: &Node) {
        self.delegate.friends.lock().unwrap().push(other.key);
        self.delegate.addrs.lock().unwrap().insert(other.key, other.addr());
    }
    pub(crate) fn group_dir(&self, id: &GroupId) -> PathBuf {
        self.delegate.store.group_dir(id)
    }
    pub(crate) fn with_group<R>(&self, id: &GroupId, f: impl FnOnce(&mut Group) -> R) -> R {
        f(self.delegate.groups.lock().unwrap().get_mut(id).expect("groupe connu"))
    }
    pub(crate) fn mark_complete(&self, v: VersionId) {
        self.delegate.complete.lock().unwrap().insert(v);
    }
}

pub(crate) async fn node(serve_blobs: bool) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let ident = Arc::new(Identity::load_or_create(dir.path()).unwrap());
    let mut alpns = vec![HEARTH_ALPN.to_vec()];
    if serve_blobs {
        alpns.push(HEARTH_BLOBS_ALPN.to_vec());
    }
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(SecretKey::from_bytes(&ident.secret_bytes()))
        .alpns(alpns)
        .bind()
        .await
        .unwrap();
    let delegate = Arc::new(Delegate {
        store: GroupStore::open(dir.path().join("hearth")).unwrap(),
        groups: Mutex::default(),
        friends: Mutex::default(),
        leases: Mutex::default(),
        invites: Mutex::default(),
        complete: Arc::default(),
        addrs: Mutex::default(),
        refuse_offers: AtomicBool::new(false),
        refused: Mutex::default(),
        world: OnceLock::new(),
        endpoint: OnceLock::new(),
    });
    let world = WorldStore::open(dir.path().join("hearth-blobs"), delegate.clone()).await.unwrap();
    delegate.world.set(world.clone()).ok().unwrap();
    delegate.endpoint.set(ep.clone()).ok().unwrap();
    let mut rb = Router::builder(ep.clone()).accept(HEARTH_ALPN, HearthHandler::new(ep.clone(), delegate.clone()));
    if serve_blobs {
        rb = rb.accept(HEARTH_BLOBS_ALPN, world.blobs_handler());
    }
    let key = ident.public_key().to_bytes();
    Node { _dir: dir, ident, key, ep, delegate, world, _router: rb.spawn() }
}

// ---------------------------------------------------------------------------------------------------------
// Aides
// ---------------------------------------------------------------------------------------------------------

pub(crate) fn pack() -> PackPin {
    PackPin {
        manifest_hash: "ab".repeat(32),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
    }
}

/// Octets pseudo-aléatoires reproductibles.
pub(crate) fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

pub(crate) const MIB: usize = 1024 * 1024;

pub(crate) fn write_world(dir: &Path) {
    std::fs::create_dir_all(dir.join("region")).unwrap();
    std::fs::create_dir_all(dir.join("playerdata")).unwrap();
    std::fs::write(dir.join("level.dat"), noise(1, 2_000)).unwrap();
    std::fs::write(dir.join("region/r.0.0.mca"), noise(2, 3 * MIB)).unwrap();
    std::fs::write(dir.join("region/r.0.1.mca"), noise(3, 4 * MIB)).unwrap();
    std::fs::write(dir.join("region/r.1.0.mca"), noise(4, 2 * MIB + 17)).unwrap();
    std::fs::write(dir.join("playerdata/0000-aaaa.dat"), noise(5, 900)).unwrap();
    // Jamais publiés.
    std::fs::write(dir.join("session.lock"), b"verrou").unwrap();
    std::fs::write(dir.join("region/r.0.0.mca.tmp"), noise(6, 1000)).unwrap();
}

/// Contenu d'un dossier (hors verrous et temporaires) : chemin relatif -> BLAKE3.
pub(crate) fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if rel.ends_with("session.lock") || rel.ends_with(".tmp") {
                    continue;
                }
                out.insert(rel, blake3::hash(&std::fs::read(&p).unwrap()).to_hex().to_string());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

pub(crate) fn version(
    signer: &Identity,
    group: GroupId,
    number: u64,
    parent: Option<VersionId>,
    collection: [u8; 32],
    total_size: u64,
    kind: VersionKind,
) -> SignedVersion {
    let header = VersionHeader {
        group_id: group,
        number,
        parent,
        epoch: 0,
        author: signer.peer_key(),
        pack_hash: pack().manifest_hash,
        created_at: 1_800_000_000 + number,
        played_secs: 600,
        kind,
        collection,
        total_size,
    };
    SignedVersion::sign(signer, header).unwrap()
}

/// Rattrape les opérations et les en-têtes de `node` auprès de `addr`.
pub(crate) async fn catch_up(node: &Node, group: &GroupId, addr: &EndpointAddr) {
    let conn = HearthConn::connect(&node.ep, addr.clone()).await.unwrap();
    let (op_seq, heads) = node.with_group(group, |g| (g.state().op_seq, g.heads()));
    let status = conn.hello(group, op_seq, &heads).await.unwrap();
    if status.op_seq > op_seq {
        let ops = conn.fetch_ops(group, op_seq).await.unwrap();
        node.with_group(group, |g| g.append_ops(&ops)).unwrap();
    }
    let versions = conn.fetch_versions(group, 0).await.unwrap();
    let report = node.with_group(group, |g| g.add_versions(versions)).unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
}

pub(crate) async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("délai dépassé : {what}");
}
