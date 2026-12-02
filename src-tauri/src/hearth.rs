//! Hearth côté application : serveurs de groupe P2P (voir `docs/hearth.md`).
//!
//! `HearthRuntime` tient l'état des groupes (disque + mémoire), la table des baux, les statuts des membres, la file
//! d'envoi et le magasin de blobs des mondes. Il branche le protocole `cubelink/hearth/1` (`HearthDelegate`) et
//! offre les opérations que les commandes (`commands_hearth.rs`) enchaînent : sonde et synchro de fond, gouvernance
//! (propositions, votes), versions du monde, cycle du serveur dédié (démarrage, points de reprise, arrêt).
//!
//! Écarts assumés par rapport à la spec :
//! * une seule file d'envoi pour tous les groupes (`hearth/outbox/`) au lieu d'une par groupe ;
//! * le monde de la tête est matérialisé dans `hearth/<groupe>/server/world` (le dossier que lit le serveur), pas dans
//!   un `world/` à part : une copie de moins sur le disque ;
//! * une fourche se résout sans toucher à `p2p::hearth::version` : voir [`effective_heads`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use core_lib::hearth::server::{
    diagnose_failure, log_message, InstallRequest, LineSink, ServerConfig, ServerInstaller,
};
use core_lib::instance::InstanceStore;
use core_lib::types::{
    HearthBlocker, HearthBranch, HearthCard, HearthCrash, HearthDetail, HearthExport, HearthInvite, HearthMember,
    HearthMemberLite, HearthOrphan, HearthProposal, HearthSettings, HearthStateKind, HearthUnclean, HearthVersion,
    LoaderSpec,
};
use iroh::{Endpoint, EndpointAddr};
use p2p_lib::friends_db::FriendsDb;
use p2p_lib::hearth::lease::{
    arbitrate_marked, claim_outcome, decide_from, fence_action, new_lease_id, Arbitration, Claim, ClaimConflict,
    ClaimOutcome, ClaimReply, Clock, ConflictKind, Decision, FenceAction, FenceReason, FenceVerdict, HostFence, Lease,
    LeaseId, LeasePhase, LeaseTable, Observed, OnlineMember, ProbeRound, ReleaseReason, SystemClock, CLAIM_TIMEOUT,
    CONFLICT_WAIT, LEASE_RENEW_INTERVAL,
};
use p2p_lib::hearth::model::{GroupId, GroupOp, GroupState, OpHash, PackPin, Proposal, Sig, SignedOp};
use p2p_lib::hearth::outbox::{MemberReplica, Outbox, Replica};
use p2p_lib::hearth::proto::{HearthConn, HearthDelegate, NetError};
use p2p_lib::hearth::store::{Group, GroupKey, GroupStore};
use p2p_lib::hearth::sync::{
    check_incoming, human_size, FetchOptions, GroupMembers, PublishedWorld, SyncError, WorldStore,
};
use p2p_lib::hearth::version::{SignedVersion, VersionGraph, VersionHeader, VersionId, VersionKind, VersionPoint};
use p2p_lib::identity::Identity;
use p2p_lib::presence::PeerKey;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::state::{lock, now_secs, EventSink};

mod accessors;
mod blocker;
mod claim;
mod delegate;
mod finish;
mod forget;
mod hosting;
mod invites;
mod lease;
mod meta;
mod orphans;
mod outcomes;
mod probe;
mod proposals;
mod pull;
mod runner;
mod start;
mod starting;
mod state;
#[cfg(test)]
mod tests;
mod timings;
mod versions;
mod view;

use blocker::blocking_days;
pub use lease::HostParams;
use meta::{world_stats, write_atomic, GroupMeta, Meta, OrphanRecord, SessionMarker, SESSION_MARKER};
pub use outcomes::{Begin, EndHook, LeaveError, RenewTick, StartingHost};
use outcomes::{ForgetTail, ProposeErr};
use probe::Visit;
pub use runner::{ClientLauncher, RealLauncher, RealRunner, RunningServer, ServerRunner, ServerSpec};
pub use state::{
    effective_heads, parse_player_event, ActiveHost, CrashInfo, MemberStatus, Play, HOST_STEPS, JOIN_STEPS,
};
use state::{PendingInvite, UnknownMemo, CRASH_TAIL_LINES, MOD_HINT_MAX};
use timings::{
    release_reason, GcHold, CLAIM_YIELD_WAIT, FORGET_STOP_GRACE, GROUP_BYTES_EVERY, HOST_CONFIRM_WINDOW,
    INVITE_TTL_SECS, KEEP_VERSIONS_SECS, LEAVE_FLUSH_POLL, MAX_INVITES_PER_FRIEND_PER_DAY, MAX_PENDING_INVITES,
    NO_MEMBER_ONLINE, PROBE_TIMEOUT, RELEASE_BROADCAST_SHUTDOWN, SERVER_STOP_GRACE, SERVER_STOP_GRACE_SHUTDOWN,
    START_WAIT_MAX, START_WAIT_POLL,
};
pub use timings::{
    StopMode, Timings, CHECKPOINT_INTERVAL, CONFIRM_HOST, CONTINUE_AFTER_DAYS, EULA_REQUIRED, HEAD_UNAVAILABLE,
    HEARTH_DISABLED, IDLE_POLL, IDLE_STOP, LEAVE_FLUSH_WAIT, PROBE_INTERVAL, ROUND_HELLO_TIMEOUT,
    SHUTDOWN_ANNOUNCEMENT,
};
use versions::dir_size;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Lance une tâche sur le runtime courant, à défaut sur celui de Tauri.
pub(crate) fn spawn<F: Future<Output = ()> + Send + 'static>(f: F) -> JoinHandle<()> {
    match tokio::runtime::Handle::try_current() {
        Ok(h) => h.spawn(f),
        Err(_) => {
            let tauri::async_runtime::RuntimeHandle::Tokio(h) = tauri::async_runtime::handle();
            h.spawn(f)
        }
    }
}

pub fn key_hex(k: &PeerKey) -> String {
    hex::encode(k)
}

pub fn parse_key(s: &str) -> Option<PeerKey> {
    if s.len() != 64 {
        return None;
    }
    hex::decode(s).ok()?.try_into().ok()
}

fn short(k: &PeerKey) -> String {
    format!("Joueur {}", &hex::encode(k)[..6])
}

/// Comment joindre un pair (`None` : clé qui n'est pas une identité valide).
pub type AddrOf = Arc<dyn Fn(&PeerKey) -> Option<EndpointAddr> + Send + Sync>;

/// Ce que Hearth demande au réseau : le point de terminaison iroh et l'adresse d'un pair.
#[derive(Clone)]
pub struct HearthNet {
    pub endpoint: Endpoint,
    pub addr_of: AddrOf,
}

pub struct HearthRuntime {
    me: PeerKey,
    identity: Arc<Identity>,
    root: PathBuf,
    friends: Arc<FriendsDb>,
    instances: Arc<InstanceStore>,
    access: Arc<crate::authz::SessionAccess>,
    emit: EventSink,
    store: GroupStore,
    groups: Mutex<HashMap<GroupId, Arc<Mutex<Group>>>>,
    leases: Mutex<LeaseTable>,
    status: Mutex<HashMap<(GroupId, PeerKey), MemberStatus>>,
    /// Têtes inconnues qu'on a déjà tenté de rattraper auprès de chaque pair : le rattrapage complet n'est pas relancé à chaque `Hello`.
    unknown_tried: Mutex<UnknownMemo>,
    meta: Mutex<Meta>,
    /// Sérialise les enregistrements de `meta.json` : l'instantané est pris sous ce verrou, donc le dernier écrit est
    /// toujours le plus récent.
    meta_io: Mutex<()>,
    invites: Mutex<Vec<PendingInvite>>,
    /// Invitations reçues (ami, secondes Unix) sur les dernières 24 h : quota par ami, même si elles sont écartées.
    invite_log: Mutex<Vec<(PeerKey, i64)>>,
    outbox: Arc<Outbox>,
    net: Mutex<Option<HearthNet>>,
    world: OnceLock<WorldStore>,
    runner: Mutex<Arc<dyn ServerRunner>>,
    launcher: Mutex<Arc<dyn ClientLauncher>>,
    play: Mutex<HashMap<GroupId, Play>>,
    active: Mutex<HashMap<GroupId, Arc<ActiveHost>>>,
    /// Collections dont on a tout le contenu (répond à `HaveVersion`, qui est synchrone).
    complete: Mutex<HashSet<[u8; 32]>>,
    /// Le premier inventaire de `complete` (démarrage) est fini : avant, un « pas complet » est peut-être seulement « pas
    /// encore compté ».
    complete_scanned: AtomicBool,
    /// Octets des blobs de chaque groupe dans le magasin (« place prise sur ce disque »), recalculés en tâche de fond :
    /// après un rapatriement, une libération et au démarrage. La page du serveur (synchrone) ne fait que les lire.
    group_bytes: Mutex<HashMap<GroupId, u64>>,
    /// Date de la dernière mesure de chaque groupe : le ramasse-miettes, appelé à chaque synchro, ne remesure pas à chaque fois.
    group_bytes_at: Mutex<HashMap<GroupId, Instant>>,
    /// Collections qu'une restauration ou une résolution de fourche vient de rapatrier et qui n'ont pas encore leur
    /// version : le ramasse-miettes des versions n'y touche pas.
    gc_hold: Mutex<HashMap<[u8; 32], usize>>,
    /// Mondes en cours de rapatriement : pour cent.
    fetching: Mutex<HashMap<GroupId, u8>>,
    /// Groupes dont une sonde tourne déjà.
    probing: Mutex<HashSet<GroupId>>,
    background: Mutex<Vec<JoinHandle<()>>>,
    drain: Mutex<Option<p2p_lib::hearth::outbox::DrainTask>>,
    /// Hôtes dont le bail est annoncé en phase `Starting` (installation et démarrage du serveur en cours).
    starting: Mutex<HashMap<GroupId, Arc<StartingHost>>>,
    /// Versions annoncées dont la taille dépasse le seuil de croissance : refusées tant qu'une personne n'a pas confirmé
    /// (un deuxième « Jouer » après l'avertissement vaut confirmation).
    oversize: Mutex<HashSet<VersionId>>,
    /// Fin d'une partie hébergée qui s'arrête d'elle-même (plantage) : l'application arrête aussi le partage, l'accès et
    /// l'état de lancement.
    end_hook: Mutex<Option<EndHook>>,
    /// Délais des points de reprise et de l'arrêt du serveur vide.
    timings: Mutex<Timings>,
    /// Une seule fermeture générale à la fois : la seconde attend la première.
    stop_all: tokio::sync::Mutex<()>,
    /// Horloges (injectables : les tests font « dormir » la machine sans attendre).
    clock: Mutex<Arc<dyn Clock>>,
    /// Confirmations explicites d'héberger sans la majorité du groupe (`hearth_confirm_host`), valables [`HOST_CONFIRM_WINDOW`].
    confirmations: Mutex<HashMap<GroupId, Instant>>,
    /// Dernier plantage de serveur connu par groupe (hôte, mod probable) : annoncé par `LeaseRelease { Crashed }`, ou vu
    /// chez moi. Effacé dès qu'un nouveau bail est accepté ou que je lance un serveur.
    crashes: Mutex<HashMap<GroupId, (PeerKey, Option<String>)>>,
    /// Simple Voice Chat présent dans les mods d'une instance : (date du dossier `mods`, réponse), par instance.
    voice_cache: Mutex<HashMap<String, (Option<std::time::SystemTime>, bool)>>,
    me_weak: Weak<HearthRuntime>,
}

impl GroupMembers for HearthRuntime {
    fn is_member(&self, group: &GroupId, key: &PeerKey) -> bool {
        if !self.enabled() {
            return false;
        }
        self.state(group).is_some_and(|s| s.is_member(key))
    }
}

impl HearthRuntime {
    /// Ouvre `<root>/hearth` : groupes, file d'envoi, métadonnées.
    pub fn new(
        root: &Path,
        identity: Arc<Identity>,
        friends: Arc<FriendsDb>,
        instances: Arc<InstanceStore>,
        access: Arc<crate::authz::SessionAccess>,
        emit: EventSink,
    ) -> Result<Arc<Self>, String> {
        let dir = root.join("hearth");
        let store = GroupStore::open(&dir).map_err(|e| e.to_string())?;
        let outbox = Arc::new(Outbox::open(dir.join("outbox")).map_err(|e| e.to_string())?);
        let meta: Meta =
            std::fs::read(dir.join("meta.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut groups = HashMap::new();
        for id in store.list().map_err(|e| e.to_string())? {
            match store.open_group(&id) {
                Ok(g) => {
                    groups.insert(id, Arc::new(Mutex::new(g)));
                }
                Err(e) => tracing::warn!("groupe {id} ignoré : {e}"),
            }
        }
        let me = identity.public_key().to_bytes();
        Ok(Arc::new_cyclic(|w| Self {
            me,
            identity,
            root: dir,
            friends,
            instances,
            access,
            emit,
            store,
            groups: Mutex::new(groups),
            leases: Mutex::new(LeaseTable::new()),
            status: Mutex::new(HashMap::new()),
            unknown_tried: Mutex::new(UnknownMemo::default()),
            meta: Mutex::new(meta),
            meta_io: Mutex::new(()),
            invites: Mutex::new(Vec::new()),
            invite_log: Mutex::new(Vec::new()),
            outbox,
            net: Mutex::new(None),
            world: OnceLock::new(),
            runner: Mutex::new(Arc::new(RealRunner)),
            launcher: Mutex::new(Arc::new(RealLauncher)),
            play: Mutex::new(HashMap::new()),
            active: Mutex::new(HashMap::new()),
            complete: Mutex::new(HashSet::new()),
            complete_scanned: AtomicBool::new(false),
            group_bytes: Mutex::new(HashMap::new()),
            group_bytes_at: Mutex::new(HashMap::new()),
            gc_hold: Mutex::new(HashMap::new()),
            fetching: Mutex::new(HashMap::new()),
            probing: Mutex::new(HashSet::new()),
            background: Mutex::new(Vec::new()),
            drain: Mutex::new(None),
            starting: Mutex::new(HashMap::new()),
            oversize: Mutex::new(HashSet::new()),
            end_hook: Mutex::new(None),
            timings: Mutex::new(Timings::default()),
            stop_all: tokio::sync::Mutex::new(()),
            clock: Mutex::new(Arc::new(SystemClock)),
            confirmations: Mutex::new(HashMap::new()),
            crashes: Mutex::new(HashMap::new()),
            voice_cache: Mutex::new(HashMap::new()),
            me_weak: w.clone(),
        }))
    }

    fn arc(&self) -> Arc<HearthRuntime> {
        // Le runtime vit dans un `Arc` du début à la fin : le `Weak` ne peut pas être mort pendant un appel.
        self.me_weak.upgrade().expect("HearthRuntime vit dans un Arc")
    }

    pub fn me(&self) -> PeerKey {
        self.me
    }

    pub fn outbox(&self) -> &Arc<Outbox> {
        &self.outbox
    }

    /// Branche le réseau et le magasin de blobs (au démarrage du backend) ; lance les boucles de fond.
    pub fn attach(self: &Arc<Self>, net: HearthNet, world: WorldStore) {
        *lock(&self.net) = Some(net);
        let _ = self.world.set(world);
        self.start_background();
    }

    /// Remplace le lanceur de serveur (tests).
    pub fn set_runner(&self, r: Arc<dyn ServerRunner>) {
        *lock(&self.runner) = r;
    }

    /// Remplace les délais de la partie hébergée (tests).
    pub fn set_timings(&self, t: Timings) {
        *lock(&self.timings) = t;
    }

    /// Remplace le lanceur du jeu (tests).
    /// Branche la réaction de l'application à une partie dont le serveur s'arrête seul (plantage).
    pub fn set_end_hook(&self, h: EndHook) {
        *lock(&self.end_hook) = Some(h);
    }
}
