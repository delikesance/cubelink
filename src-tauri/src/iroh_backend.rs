//! Backend P2P réel (tâches INT / INT2) : UN `Endpoint` iroh, UN `Router`.
//!
//! Décisions :
//! - Endpoint créé par `relay::build_endpoint_with` avec la clé de `Identity::secret_bytes()` : aucun relais (#55).
//!   Découverte : DHT Mainline en production, dossier partagé en mode test (`IrohOptions::lookup`). Le port UDP est
//!   ouvert sur la box par `portmap::DirectPortmap` (UPnP / NAT-PMP / PCP). Le code ami ne porte que la clé.
//! - Le Router enregistre, tous fournis par p2p : ami, présence, contrôle de transfert + blobs
//!   (`IrohTransport::handlers_dynamic`, hôte courant lu à chaque requête), manifeste (`ManifestServer`)
//!   et tunnel (`HostTunnel::attach/handler`).
//! - `unknown_mods` : le manifeste porte le sha1 des jars (revendication de l'hôte, vérifiée à la réception par
//!   p2p). `JoinPlan.unknown_mods` est calculé AVANT téléchargement (`find_unknown_from_manifest`) ; les jars
//!   non vérifiables vont dans `unknown_unchecked`. `P2pBackend::find_unknown_mods` (sha1 locaux des jars
//!   reçus) reste la re-vérification locale après réception.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use core_lib::instance::InstanceKind;
use core_lib::manifest::{build_manifest, ManifestOptions};
use core_lib::types::{
    Error, Friend, ManifestFile, Presence, Result as CoreResult, Settings, TransferProgress, VerifyCode,
};
use core_lib::unknown_mods::UnknownReport;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use p2p_lib::friend_code::{self, FriendCodePayload};
use p2p_lib::friend_proto::{self, FriendConfig, FriendEvent, FriendService};
use p2p_lib::friends_db::{FriendsDb, PeerAddr};
use p2p_lib::hearth::proto::{HearthHandler, HEARTH_ALPN, HEARTH_BLOBS_ALPN};
use p2p_lib::invite::{send_invite as p2p_send_invite, InviteHandler, InviteMessage, INVITE_ALPN};
use p2p_lib::join_request::{
    send_join_request as p2p_send_join_request, Decision, JoinAnswer, JoinPolicy, JoinRequestEvent, JoinRequestHandler,
    JOIN_REQUEST_ALPN,
};
use p2p_lib::manifest_channel::{
    fetch_group_manifest as p2p_fetch_group_manifest, fetch_manifest as p2p_fetch_manifest, ManifestServer,
};
use p2p_lib::presence::PeerKey;
use p2p_lib::presence::{ping_reach, PresenceConfig, PresenceService, PRESENCE_ALPN};
use p2p_lib::reach::Reach;
use p2p_lib::relay;
use p2p_lib::transfer::plan::Plan;
use p2p_lib::transfer::recv::RecvOptions;
use p2p_lib::transfer::resume::{ResumableReceive, ResumeConfig};
use p2p_lib::transfer::send::{
    BlobTransport, FetchRequest, Host, IrohTransport, ServeIndex, ServeLimits, CONTROL_ALPN,
};
use p2p_lib::tunnel::{GuestTunnel, HostTunnel, TunnelAuthorizer, TunnelConfig, TUNNEL_ALPN};

use crate::authz::FriendsAuthz;
use crate::error::{sanitize, user_msg};
use crate::p2p_backend::{BoxFuture, Cmd, HostManifest, NetTest, P2pBackend, ProgressFn, TransferControl};
use crate::state::{lock, AppState, EventSink};

pub use p2p_lib::manifest_channel::MANIFEST_ALPN;
/// Sans aucun octet reçu pendant ce délai, le transfert passe en `failed` (message français).
pub const DEFAULT_INACTIVITY: Duration = Duration::from_secs(60);
/// Un téléchargement muet depuis ce délai est interrompu : l'adresse de l'hôte est re-résolue puis on réessaie.
pub const DEFAULT_STALL_RETRY: Duration = Duration::from_secs(15);
/// Délai laissé au transfert pour s'arrêter proprement après l'annulation d'inactivité.
const WATCHDOG_GRACE: Duration = Duration::from_secs(5);

/// Calcule les mods hors catalogues (Modrinth, CurseForge) d'un dossier de jeu (injectable pour les tests).
pub type UnknownFn = Arc<dyn Fn(Vec<ManifestFile>, PathBuf) -> BoxFuture<'static, Vec<String>> + Send + Sync>;

fn default_unknown() -> UnknownFn {
    Arc::new(|files, dir| {
        Box::pin(async move {
            let p = crate::commands_browse::providers();
            core_lib::unknown_mods::find_unknown(&files, &dir, &p.modrinth, &p.cf)
                .await
                .map(|r| r.unknown)
                .unwrap_or_default()
        })
    })
}

/// Analyse avant téléchargement sur les sha1 du manifeste (injectable pour les tests).
pub type ManifestUnknownFn = Arc<dyn Fn(Vec<ManifestFile>) -> BoxFuture<'static, UnknownReport> + Send + Sync>;

fn default_manifest_unknown() -> ManifestUnknownFn {
    Arc::new(|files| {
        Box::pin(async move {
            let p = crate::commands_browse::providers();
            core_lib::unknown_mods::find_unknown_from_manifest(&files, &p.modrinth, &p.cf).await
        })
    })
}

#[derive(Clone)]
pub struct IrohOptions {
    /// Ouvre le port UDP sur la box (UPnP / NAT-PMP / PCP). `false` dans les tests : ne rien ouvrir sur la box de la
    /// machine de test.
    pub portmap: bool,
    pub unknown_finder: UnknownFn,
    pub manifest_unknown_finder: ManifestUnknownFn,
    pub resume: ResumeConfig,
    pub friend: FriendConfig,
    pub presence: PresenceConfig,
    /// Où publier nos adresses et chercher celles des amis (le code ami ne porte que la clé) : DHT Mainline en
    /// production (#136) ; dossier partagé en mode test, sans rien sur Internet.
    pub lookup: relay::Lookup,
    /// Délai sans octet reçu avant l'échec `failed` d'un transfert d'invité.
    pub inactivity: Duration,
    /// Délai sans octet reçu avant d'interrompre le fichier en cours pour re-résoudre l'hôte et reprendre.
    pub stall_retry: Duration,
}

impl Default for IrohOptions {
    fn default() -> Self {
        Self {
            portmap: true,
            lookup: relay::Lookup::Dht,
            unknown_finder: default_unknown(),
            manifest_unknown_finder: default_manifest_unknown(),
            resume: ResumeConfig::default(),
            friend: FriendConfig::default(),
            presence: PresenceConfig::default(),
            inactivity: DEFAULT_INACTIVITY,
            stall_retry: DEFAULT_STALL_RETRY,
        }
    }
}

// ---------- état de partage (hôte) ----------

/// Hôte courant (instance partagée) lu par les handlers de p2p à chaque requête ; `None` = rien de partagé.
#[derive(Default)]
struct ShareState {
    cur: RwLock<Option<Arc<Host>>>,
}

impl ShareState {
    fn current(&self) -> Option<Arc<Host>> {
        self.cur.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn set(&self, s: Option<Arc<Host>>) {
        *self.cur.write().unwrap_or_else(|e| e.into_inner()) = s;
    }
}

// ---------- invité : transport enveloppé ----------

struct Fetcher {
    inner: Arc<IrohTransport>,
    /// Test : fait échouer le n-ième `fetch` (1 = premier), une fois, par une coupure réseau.
    cut_at: Arc<Mutex<Option<usize>>>,
    calls: AtomicUsize,
    /// Dernière activité (octets reçus) : alimente le délai d'inactivité.
    activity: Arc<Activity>,
    /// Silence maximal d'un téléchargement avant de le relancer.
    stall_retry: Duration,
    /// Re-résout l'adresse de l'hôte (appelé avant chaque reprise après erreur ou silence).
    refresh: Arc<dyn Fn() + Send + Sync>,
    /// Vrai après une tentative en échec : la prochaine re-résout l'hôte.
    dirty: std::sync::atomic::AtomicBool,
}

/// Instant de la dernière activité, en millisecondes depuis la création.
pub struct Activity {
    start: std::time::Instant,
    last_ms: std::sync::atomic::AtomicU64,
}

impl Activity {
    pub fn new() -> Self {
        Self { start: std::time::Instant::now(), last_ms: std::sync::atomic::AtomicU64::new(0) }
    }
    pub fn touch(&self) {
        self.last_ms.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    pub fn idle(&self) -> Duration {
        Duration::from_millis(
            (self.start.elapsed().as_millis() as u64).saturating_sub(self.last_ms.load(Ordering::Relaxed)),
        )
    }
}

impl Default for Activity {
    fn default() -> Self {
        Self::new()
    }
}

/// Message d'échec d'un transfert figé.
pub fn inactivity_message(d: Duration) -> String {
    format!(
        "le transfert est figé : aucune donnée reçue depuis {} s. L'ami est peut-être déconnecté ou a redémarré son partage : vérifiez qu'il est en ligne, puis réessayez",
        d.as_secs()
    )
}

/// Exécute `fut` en surveillant l'inactivité. Après `inactivity` sans activité (hors pause), appelle `cancel`
/// puis laisse `grace` pour s'arrêter ; renvoie alors `Error::Other(inactivity_message)`.
pub async fn run_with_watchdog<T>(
    fut: impl std::future::Future<Output = CoreResult<T>>,
    activity: &Activity,
    paused: impl Fn() -> bool,
    cancel: impl Fn(),
    inactivity: Duration,
    poll: Duration,
    grace: Duration,
) -> CoreResult<T> {
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(poll);
    let mut fired: Option<std::time::Instant> = None;
    loop {
        tokio::select! {
            r = &mut fut => {
                return match (r, fired) {
                    (Err(_), Some(_)) => Err(Error::Other(inactivity_message(inactivity))),
                    (r, _) => r,
                };
            }
            _ = tick.tick() => {
                if let Some(t) = fired {
                    if t.elapsed() >= grace {
                        return Err(Error::Other(inactivity_message(inactivity)));
                    }
                } else if paused() {
                    activity.touch();
                } else if activity.idle() >= inactivity {
                    fired = Some(std::time::Instant::now());
                    cancel();
                }
            }
        }
    }
}

impl BlobTransport for Fetcher {
    async fn serve(&self, _host: Arc<Host>) -> CoreResult<()> {
        Ok(())
    }

    async fn fetch(
        &self,
        peer: &str,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> CoreResult<()> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut c = lock(&self.cut_at);
            if *c == Some(n) {
                *c = None;
                return Err(Error::Network("coupure simulée".into()));
            }
        }
        // Après un échec ou un silence, l'hôte a pu redémarrer : on re-résout son adresse avant de réessayer.
        if self.dirty.swap(false, Ordering::SeqCst) {
            (self.refresh)();
        }
        let (act, local) = (self.activity.clone(), Arc::new(Activity::new()));
        let l2 = local.clone();
        let counted = move |n: u64| {
            act.touch();
            l2.touch();
            on_bytes(n);
        };
        let fut = self.inner.fetch(peer, req, &counted, cancel);
        tokio::pin!(fut);
        let res = loop {
            tokio::select! {
                r = &mut fut => break r,
                _ = tokio::time::sleep(Duration::from_millis(250).min(self.stall_retry)) => {
                    if local.idle() >= self.stall_retry {
                        // Muet : on abandonne ce fichier ; la reprise (backoff p2p) re-résout l'hôte et rouvre
                        // des connexions neuves (celles en cache sont peut-être mortes : hôte redémarré).
                        self.inner.forget_peer(peer);
                        break Err(Error::Network("l'ami ne répond plus".into()));
                    }
                }
            }
        };
        if matches!(res, Err(ref e) if !matches!(e, Error::Cancelled)) {
            self.dirty.store(true, Ordering::SeqCst);
        }
        res
    }
}

// ---------- adresses de contact des amis ----------

/// Pur : IP connues d'un pair après une observation. Union bornée (`MAX_PEER_ADDRS`), l'observation la plus récente en
/// tête. Une seule observation, peut-être inatteignable (VPN, carte virtuelle, ancienne session), n'écrase donc jamais
/// des IP déjà connues ; les plus anciennes sortent en premier.
pub fn merge_ips(old: &[SocketAddr], new: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut ips: Vec<SocketAddr> = Vec::new();
    for ip in new.iter().chain(old) {
        if !ips.contains(ip) && ips.len() < p2p_lib::friends_db::MAX_PEER_ADDRS {
            ips.push(*ip);
        }
    }
    ips
}

/// `EndpointAddr` d'un pair à partir de ses IP. Aucun relais n'est conservé (#55).
fn addr_of_ips(id: EndpointId, ips: &[SocketAddr]) -> EndpointAddr {
    ips.iter().fold(EndpointAddr::new(id), |a, ip| a.with_ip_addr(*ip))
}

/// Ligne de base : les IP dans l'ordre de récence (la plus récente en tête), jamais de relais.
fn to_peer_addr(ips: &[SocketAddr]) -> PeerAddr {
    PeerAddr {
        relay: None,
        addrs: ips.iter().map(ToString::to_string).take(p2p_lib::friends_db::MAX_PEER_ADDRS).collect(),
    }
}

/// Reconstruit une adresse iroh depuis la base ; IP illisibles : ignorées. Le relais mémorisé (anciennes versions :
/// relais n0) est ignoré, on ne contacte aucun relais.
pub fn addr_from_stored(key_hex: &str, p: &PeerAddr) -> Option<EndpointAddr> {
    let bytes: [u8; 32] = hex::decode(key_hex).ok()?.try_into().ok()?;
    let mut a = EndpointAddr::new(EndpointId::from_bytes(&bytes).ok()?);
    for ip in p.addrs.iter().filter_map(|s| s.parse::<SocketAddr>().ok()) {
        a = a.with_ip_addr(ip);
    }
    Some(a)
}

/// Tout ce qui retient comment joindre un pair : mémoire (présence, transport, `peers`) et base.
#[derive(Clone)]
struct AddrBook {
    peers: Arc<Mutex<HashMap<String, EndpointAddr>>>,
    /// IP de chaque pair dans l'ordre de récence (un `EndpointAddr` les range par ordre de tri, pas de récence).
    order: Arc<Mutex<HashMap<String, Vec<SocketAddr>>>>,
    /// Faible : le service de présence détient le destinataire d'adresses (pas de cycle).
    presence: std::sync::Weak<PresenceService>,
    transport: Arc<IrohTransport>,
    db: Arc<FriendsDb>,
}

impl AddrBook {
    /// Fusionne, applique et persiste (seulement si l'adresse a changé). Ne journalise aucune adresse.
    fn remember(&self, addr: EndpointAddr) {
        let key = hex::encode(addr.id.as_bytes());
        let new_ips: Vec<SocketAddr> = addr.ip_addrs().copied().collect();
        let (merged, ordered) = {
            let (mut peers, mut order) = (lock(&self.peers), lock(&self.order));
            let known = order.get(&key).cloned().unwrap_or_default();
            let ordered = merge_ips(&known, &new_ips);
            let merged = addr_of_ips(addr.id, &ordered);
            if peers.get(&key) == Some(&merged) && known == ordered {
                return;
            }
            peers.insert(key.clone(), merged.clone());
            order.insert(key.clone(), ordered.clone());
            (merged, ordered)
        };
        if let Some(p) = self.presence.upgrade() {
            p.add_addr(merged.clone());
        }
        self.transport.add_peer(merged.clone());
        if let Err(e) = self.db.set_friend_addr(&key, &to_peer_addr(&ordered)) {
            tracing::warn!("adresse d'ami non persistée : {e}");
        }
    }
}

/// Autorisation du manifeste côté hôte : comme `FriendsAuthz`, mais avec la RAISON du refus
/// (pas ami, partage de mods désactivé, ou rien de partagé), annoncée à l'invité.
struct HostAuthz {
    authz: Arc<FriendsAuthz>,
    share_mods: Arc<dyn Fn() -> bool + Send + Sync>,
    share: Arc<ShareState>,
}

impl p2p_lib::transfer::send::PeerAuthorizer for HostAuthz {
    fn is_allowed(&self, public_key: &str) -> bool {
        p2p_lib::transfer::send::PeerAuthorizer::is_allowed(self.authz.as_ref(), public_key)
    }
    fn admitted(&self, public_key: &str) {
        p2p_lib::transfer::send::PeerAuthorizer::admitted(self.authz.as_ref(), public_key)
    }
    fn denial(&self, public_key: &str) -> Reach {
        let key = public_key.to_lowercase();
        let join =
            hex::decode(&key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()).map(|k| self.authz.join_denial(&k));
        if join.is_none() || join == Some(Reach::NotFriend) {
            Reach::NotFriend
        } else if !(self.share_mods)() {
            Reach::SharingOff
        } else if self.share.current().is_none() {
            Reach::NothingShared
        } else {
            // Ami (ou membre du groupe), mais pas invité pour cette partie : il peut demander à rejoindre.
            Reach::NotInvited
        }
    }
}

/// Règle de jonction vue par le protocole de demande : une partie est partagée tant que l'hôte sert un manifeste ;
/// l'accès accordé va dans `SessionAccess`.
struct HostJoinPolicy {
    share: Arc<ShareState>,
    authz: Arc<FriendsAuthz>,
}

impl JoinPolicy for HostJoinPolicy {
    fn is_sharing(&self) -> bool {
        // Un serveur de groupe n'accepte pas de demande à rejoindre : seuls ses membres y entrent (docs/hearth.md § 2).
        self.share.current().is_some() && !self.authz.access().serving_group()
    }
    fn is_allowed(&self, key: &PeerKey) -> bool {
        self.authz.may_join(key)
    }
    fn grant(&self, key: &PeerKey) {
        self.authz.access().allow_friend(key, crate::guest_pass::PassOrigin::Request);
    }
}

/// Délai de la vérification « l'ami est-il joignable ? » avant un join (échec rapide).
pub const REACH_TIMEOUT: Duration = Duration::from_secs(8);

// ---------- le backend ----------

pub struct IrohBackend {
    endpoint: Endpoint,
    router: Router,
    friends_svc: FriendService,
    /// Base des amis, fermée à l'arrêt : libère `friends.db` même si des tâches de fond gardent encore un `Arc`.
    friends_db: Arc<FriendsDb>,
    presence: Arc<PresenceService>,
    transport: Arc<IrohTransport>,
    share: Arc<ShareState>,
    manifest_srv: ManifestServer,
    tunnel: HostTunnel,
    peers: Arc<Mutex<HashMap<String, EndpointAddr>>>,
    book: AddrBook,
    guest_tunnel: tokio::sync::Mutex<Option<GuestTunnel>>,
    /// Tâche qui relaie `tunnel://state` pour le tunnel invité ouvert (annulée avant sa fermeture).
    tunnel_watch: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    emit: EventSink,
    instances: Arc<core_lib::instance::InstanceStore>,
    store: Arc<core_lib::store::index::StoreIndex>,
    store_root: PathBuf,
    settings: Arc<Mutex<Settings>>,
    authz: Arc<FriendsAuthz>,
    join_requests: JoinRequestHandler,
    hearth: Arc<crate::hearth::HearthRuntime>,
    opts: IrohOptions,
    cut_at: Arc<Mutex<Option<usize>>>,
    /// Dossier des instantanés de config servis (un sous-dossier par instance partagée).
    snap_root: PathBuf,
    /// Instance actuellement partagée (pour recalculer son manifeste si un fichier dérive).
    current_share: Mutex<Option<String>>,
    resharing: AtomicBool,
    /// Port ouvert sur la box par nous (sans relais, Iroh ne le fait pas lui-même). Tenu tant que le backend vit.
    portmap: Option<p2p_lib::portmap::DirectPortmap>,
    me: std::sync::Weak<IrohBackend>,
}

fn net_err(e: impl std::fmt::Display) -> String {
    sanitize(&e.to_string())
}

/// Crée l'état complet avec ce backend réel (production et tests d'intégration).
pub async fn start_app(
    root: &std::path::Path,
    emit: EventSink,
    opts: IrohOptions,
) -> std::result::Result<(Arc<AppState>, Arc<IrohBackend>), String> {
    let st = Arc::new(AppState::new(root, emit, Arc::new(crate::p2p_backend::UnavailableBackend))?);
    let be = IrohBackend::start(&st, opts).await?;
    st.set_backend(be.clone());
    Ok((st, be))
}

impl IrohBackend {
    pub async fn start(st: &Arc<AppState>, opts: IrohOptions) -> std::result::Result<Arc<Self>, String> {
        let alpns: Vec<Vec<u8>> = [
            friend_proto::ALPN,
            PRESENCE_ALPN,
            INVITE_ALPN,
            JOIN_REQUEST_ALPN,
            CONTROL_ALPN,
            iroh_blobs::ALPN,
            MANIFEST_ALPN,
            TUNNEL_ALPN,
            HEARTH_ALPN,
            HEARTH_BLOBS_ALPN,
        ]
        .iter()
        .map(|a| a.to_vec())
        .collect();
        let secret = SecretKey::from_bytes(&st.identity.secret_bytes());
        // Port UDP fixe (choisi au premier lancement) : les adresses mémorisées par les amis ne se périment plus à chaque
        // démarrage ; occupé, repli sur un port libre.
        let port = relay::load_or_pick_port(&st.paths.p2p);
        let endpoint = relay::build_endpoint_with(secret, alpns, Some(port), opts.lookup.clone())
            .await
            .map_err(|e| user_msg(&e))?;
        // Sans relais, Iroh n'ouvre pas de port sur la box : on le fait toujours (sauf dans les tests, `opts.portmap`).
        let portmap = opts.portmap.then(|| p2p_lib::portmap::DirectPortmap::spawn(endpoint.clone())).flatten();

        let settings = st.settings.clone();
        let share_mods: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || lock(&settings).share_mods);
        let authz = Arc::new(FriendsAuthz::new(st.friends.clone(), share_mods, st.access.clone()));
        let share = Arc::new(ShareState::default());

        // Amis.
        let (acc_tx, mut acc_rx) = tokio::sync::mpsc::unbounded_channel::<[u8; 32]>();
        let emit = st.emit.clone();
        let sink: friend_proto::EventSink = Arc::new(move |ev| match ev {
            FriendEvent::IncomingRequest(r) => {
                if let Ok(v) = serde_json::to_value(&r) {
                    emit("friend://request", v);
                }
            }
            FriendEvent::Accepted(f) => {
                emit("friend://accepted", serde_json::json!({ "public_key": f.public_key, "name": f.name }));
                if let Some(k) = hex::decode(&f.public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) {
                    let _ = acc_tx.send(k);
                }
            }
            FriendEvent::RequestRemoved(k) => emit("friend://request_removed", serde_json::json!({ "public_key": k })),
            FriendEvent::Refused(k) => emit("friend://refused", serde_json::json!({ "public_key": k })),
            FriendEvent::Expired(k) => emit("friend://request_expired", serde_json::json!({ "public_key": k })),
        });
        let friends_svc =
            FriendService::attach(endpoint.clone(), st.identity.clone(), st.friends.clone(), sink, opts.friend.clone())
                .map_err(|e| user_msg(&e))?;
        friends_svc.set_code_token(st.code_token());

        // Présence.
        let emit = st.emit.clone();
        let seen = st.last_seen.clone();
        let psink: p2p_lib::presence::EventSink = Arc::new(move |e| {
            // En ligne ou qui vient de partir : l'ami était là à cet instant.
            seen.touch(&hex::encode(e.public_key), crate::state::now_secs());
            emit(
                "friend://presence",
                serde_json::json!({ "public_key": hex::encode(e.public_key), "presence": e.presence, "in_game": e.in_game }),
            );
        });
        // Adresses mémorisées lors d'une session précédente : disponibles dès la première sonde.
        let _ = st.friends.prune_friend_addrs();
        let saved = st.friends.list_friend_addrs().unwrap_or_default();
        // L'ordre de récence mémorisé en base (la plus récente en tête) est repris tel quel.
        let stored_order: Vec<(String, Vec<SocketAddr>)> =
            saved.iter().map(|(k, p)| (k.clone(), p.addrs.iter().filter_map(|a| a.parse().ok()).collect())).collect();
        let stored: Vec<(String, EndpointAddr)> =
            saved.into_iter().filter_map(|(k, p)| addr_from_stored(&k, &p).map(|a| (k, a))).collect();
        let presence = Arc::new(PresenceService::start_with_addrs(
            endpoint.clone(),
            authz.clone(),
            psink,
            opts.presence,
            stored.iter().map(|(_, a)| a.clone()).collect(),
        ));
        // Annonce aux amis qu'un jeu tourne ici (relu à chaque sonde) : « Demander à rejoindre » n'a de sens que pour un ami en jeu.
        // Référence faible : l'état de l'application possède ce backend.
        let weak = Arc::downgrade(st);
        // « En jeu » = un jeu tourne OU je partage une partie (c'est ce que `friend_join_request` exige de l'hôte ; un partage peut
        // exister sans jeu enregistré, par exemple partage de fichiers seul).
        presence.set_in_game_source(Arc::new(move || {
            weak.upgrade().is_some_and(|s| lock(&s.game).is_some() || lock(&s.host).as_ref().is_some_and(|h| h.sharing))
        }));

        // Un transport (magasin de blobs partagé hôte/invité) ; ses handlers lisent l'hôte courant à chaque requête.
        let transport = Arc::new(
            IrohTransport::new(endpoint.clone(), st.paths.p2p.join("guest-blobs")).await.map_err(|e| user_msg(&e))?,
        );
        // Modpacks des serveurs de groupe, servis aux membres même sans partie partagée (« Installer le modpack »).
        let packs = crate::hearth_pack_serve::GroupPacks::new(
            st.hearth.clone(),
            st.instances.clone(),
            st.paths.p2p.join("share-snapshot"),
        );
        let (sh, gp) = (share.clone(), packs.clone());
        let (control, blobs) = transport.handlers_multi(Arc::new(move || {
            let mut hosts: Vec<Arc<Host>> = sh.current().into_iter().collect();
            hosts.extend(gp.hosts());
            hosts
        }));
        let share_for_manifest: Arc<dyn Fn() -> bool + Send + Sync> = {
            let settings = st.settings.clone();
            Arc::new(move || lock(&settings).share_mods)
        };
        let manifest_srv = ManifestServer::new(Arc::new(HostAuthz {
            authz: authz.clone(),
            share_mods: share_for_manifest,
            share: share.clone(),
        }));
        manifest_srv.set_group_source(Arc::new(crate::hearth_pack_serve::GroupPackServer(packs)));
        let tunnel_authz: Arc<dyn TunnelAuthorizer> = authz.clone();
        let tunnel = HostTunnel::attach(tunnel_authz, TunnelConfig::default());
        let peers: Arc<Mutex<HashMap<String, EndpointAddr>>> = Arc::new(Mutex::new(stored.iter().cloned().collect()));
        for (_, a) in &stored {
            transport.add_peer(a.clone());
        }
        let order: Arc<Mutex<HashMap<String, Vec<SocketAddr>>>> =
            Arc::new(Mutex::new(stored_order.into_iter().collect()));
        let book = AddrBook {
            peers: peers.clone(),
            order,
            presence: Arc::downgrade(&presence),
            transport: transport.clone(),
            db: st.friends.clone(),
        };
        let sink_book = book.clone();
        let friend_book = book.clone();
        presence.set_addr_sink(Arc::new(move |a| sink_book.remember(a)));
        // Demandeur accepté : son adresse est retenue avant la réponse d'acceptation.
        friends_svc.set_addr_sink(Arc::new(move |a| friend_book.remember(a)));
        // Invitations reçues : file en mémoire de l'état (référence faible : le backend vit dans l'état).
        let weak_st = Arc::downgrade(st);
        let invite_sink: p2p_lib::invite::InviteSink = Arc::new(move |key, msg| {
            if let Some(st) = weak_st.upgrade() {
                st.invite_received(&hex::encode(key), msg);
            }
        });
        let invite_handler = InviteHandler::new(authz.clone(), invite_sink);
        // Demandes à rejoindre reçues : file de l'état + événements `friend://join_request(s)`.
        let weak_st = Arc::downgrade(st);
        let join_sink: p2p_lib::join_request::JoinRequestSink = Arc::new(move |ev| {
            if let Some(st) = weak_st.upgrade() {
                match ev {
                    JoinRequestEvent::Received(k) => st.join_request_received(&hex::encode(k)),
                    JoinRequestEvent::Ended(k) => st.join_request_ended(&hex::encode(k)),
                }
            }
        });
        let join_policy = Arc::new(HostJoinPolicy { share: share.clone(), authz: authz.clone() });
        let join_requests = JoinRequestHandler::new(authz.clone(), join_policy, join_sink);
        // Serveurs de groupe : protocole `cubelink/hearth/1` et blobs des mondes (magasin dédié, accès réservé aux membres).
        let hearth = st.hearth.clone();
        let world = p2p_lib::hearth::sync::WorldStore::open(st.paths.root.join("hearth").join("blobs"), hearth.clone())
            .await
            .map_err(|e| e.to_string())?;
        let hearth_handler = HearthHandler::new(endpoint.clone(), hearth.clone());
        let router = Router::builder(endpoint.clone())
            .accept(friend_proto::ALPN, friends_svc.handler())
            .accept(PRESENCE_ALPN, presence.handler())
            .accept(INVITE_ALPN, invite_handler)
            .accept(JOIN_REQUEST_ALPN, join_requests.clone())
            .accept(CONTROL_ALPN, control)
            .accept(iroh_blobs::ALPN, blobs)
            .accept(MANIFEST_ALPN, manifest_srv.handler())
            .accept(TUNNEL_ALPN, tunnel.handler())
            .accept(HEARTH_ALPN, hearth_handler)
            .accept(HEARTH_BLOBS_ALPN, world.blobs_handler())
            .spawn();
        let addr_peers = peers.clone();
        let addr_of: crate::hearth::AddrOf = Arc::new(move |k| {
            if let Some(a) = lock(&addr_peers).get(&hex::encode(k)) {
                return Some(a.clone());
            }
            EndpointId::from_bytes(k).ok().map(EndpointAddr::new)
        });
        hearth.attach(crate::hearth::HearthNet { endpoint: endpoint.clone(), addr_of }, world);
        // Un serveur de groupe qui s'arrête tout seul (plantage) passe par la même fin de partie qu'un arrêt demandé :
        // publication, bail relâché, partage fermé, accès retiré, état de lancement remis à zéro.
        let app = Arc::downgrade(st);
        hearth.set_end_hook(Arc::new(move |gid| {
            let app = app.clone();
            Box::pin(async move {
                if let Some(st) = app.upgrade() {
                    st.hearth_stop_inner(gid).await;
                }
            })
        }));

        // Les adresses de l'appareil changent (réseau, IPv6, adresse ouverte sur la box quelques secondes après le
        // démarrage) : `friend://code_changed` dit à l'écran du code ami de le redemander.
        {
            let (ep, emit) = (endpoint.clone(), st.emit.clone());
            tokio::spawn(async move {
                use iroh::Watcher as _;
                let mut w = ep.watch_addr();
                loop {
                    tokio::select! {
                        _ = ep.closed() => break,
                        r = w.updated() => {
                            if r.is_err() {
                                break;
                            }
                            emit("friend://code_changed", serde_json::json!({}));
                        }
                    }
                }
            });
        }

        let be = Arc::new_cyclic(|me| Self {
            portmap,
            endpoint,
            router,
            friends_svc,
            friends_db: st.friends.clone(),
            presence: presence.clone(),
            transport,
            share,
            manifest_srv,
            tunnel,
            peers,
            book,
            guest_tunnel: tokio::sync::Mutex::new(None),
            tunnel_watch: std::sync::Mutex::new(None),
            emit: st.emit.clone(),
            instances: st.instances.clone(),
            store: st.store.clone(),
            store_root: st.paths.store.clone(),
            settings: st.settings.clone(),
            authz,
            join_requests,
            hearth: st.hearth.clone(),
            opts,
            cut_at: Arc::default(),
            snap_root: st.paths.p2p.join("share-snapshot"),
            current_share: Mutex::new(None),
            resharing: AtomicBool::new(false),
            me: me.clone(),
        });
        // Une acceptation (nous étions demandeur) : sonde l'ami tout de suite.
        let weak = Arc::downgrade(&be);
        tokio::spawn(async move {
            while let Some(k) = acc_rx.recv().await {
                let Some(be) = weak.upgrade() else { break };
                let p = be.presence.clone();
                tokio::spawn(async move {
                    p.probe_now(k).await;
                });
            }
        });
        Ok(be)
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Mémorise comment joindre un pair (code ami, découverte manuelle, tests).
    pub fn add_peer_addr(&self, addr: EndpointAddr) {
        self.book.remember(addr);
    }

    /// Avant un join : sonde l'ami (adresse fraîche mémorisée) et dit pourquoi il n'est pas joignable.
    /// Échoue vite (`REACH_TIMEOUT`) avec un message distinct : hors ligne / ne nous a pas comme ami.
    pub async fn ensure_reachable(&self, key: &str) -> std::result::Result<(), String> {
        let bytes: [u8; 32] = hex::decode(key).ok().and_then(|b| b.try_into().ok()).ok_or("clé publique invalide")?;
        let hint = lock(&self.peers).get(key).cloned();
        let res = tokio::time::timeout(REACH_TIMEOUT, ping_reach(&self.endpoint, bytes, hint)).await;
        match res {
            Ok(Ok(addr)) => {
                self.book.remember(addr);
                Ok(())
            }
            Ok(Err(r)) => Err(r.message().to_string()),
            Err(_) => Err(Reach::Offline.message().to_string()),
        }
    }

    fn addr_for(&self, key: &str) -> std::result::Result<EndpointAddr, String> {
        if let Some(a) = lock(&self.peers).get(key) {
            return Ok(a.clone());
        }
        let bytes: [u8; 32] = hex::decode(key).ok().and_then(|b| b.try_into().ok()).ok_or("clé publique invalide")?;
        let id = EndpointId::from_bytes(&bytes).map_err(|_| "clé publique invalide".to_string())?;
        Ok(EndpointAddr::new(id))
    }

    /// Test : fait échouer le n-ième téléchargement de fichier (1 = premier) par une coupure.
    pub fn inject_cut_at_fetch(&self, n: usize) {
        *lock(&self.cut_at) = Some(n);
    }

    /// Test : vrai si la coupure injectée a eu lieu.
    pub fn cut_consumed(&self) -> bool {
        lock(&self.cut_at).is_none()
    }

    pub async fn shutdown(&self) {
        self.hearth.shutdown().await;
        self.close_guest_tunnel().await;
        self.presence.stop().await;
        let _ = self.router.shutdown().await;
        self.friends_db.close();
    }

    // ----- hôte -----

    /// Construit le manifeste de l'instance et le sert aux amis acceptés (si `share_mods`).
    pub async fn share_instance(&self, instance_id: &str) -> std::result::Result<(), String> {
        let share_mods = lock(&self.settings).share_mods;
        if !share_mods {
            return Err("le partage de mods avec vos amis est désactivé dans les paramètres".into());
        }
        let inst = self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if self.instances.kind(instance_id).map_err(|e| user_msg(&e))? != InstanceKind::Own {
            return Err("seule une de vos instances peut être partagée".into());
        }
        let game_dir = self.instances.game_dir(instance_id).map_err(|e| user_msg(&e))?;
        let (gd, i2) = (game_dir.clone(), inst.clone());
        let opts = ManifestOptions { include_config: true, ..ManifestOptions::default() };
        // Les configs sont COPIÉES puis hachées (le jeu les réécrit en permanence) ; les mods sont servis
        // depuis le jeu et revérifiés à la demande (voir `Host::set_on_drift`).
        let snap = self.snap_root.join(instance_id);
        let snap2 = snap.clone();
        let manifest = tokio::task::spawn_blocking(move || {
            let mut m = build_manifest(&i2, &gd, &opts)?;
            p2p_lib::snapshot::snapshot_config(&mut m, &gd, &snap2)?;
            Ok::<_, Error>(m)
        })
        .await
        .map_err(|_| "calcul du manifeste interrompu".to_string())?
        .map_err(|e| user_msg(&e))?;
        let index = ServeIndex::from_manifest_with(&manifest, |rel| {
            if rel.starts_with(p2p_lib::snapshot::SNAPSHOT_PREFIX) {
                snap.join(rel)
            } else {
                game_dir.join(rel)
            }
        })
        .map_err(|e| user_msg(&e))?;
        let host = Host::new(index, self.authz.clone(), ServeLimits::default());
        let me = self.me.clone();
        host.set_on_drift(Arc::new(move || {
            if let Some(be) = me.upgrade() {
                // `share_instance` n'est pas `Send` : exécuté sur un thread bloquant dédié.
                let h = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || h.block_on(be.reshare_current()));
            }
        }));
        self.manifest_srv.set(Some(&manifest)).map_err(|e| user_msg(&e))?;
        self.share.set(Some(host));
        *lock(&self.current_share) = Some(instance_id.to_string());
        Ok(())
    }

    /// Un fichier de l'hôte a changé depuis le manifeste : le recalcule (une seule fois à la fois) pour que
    /// le prochain essai de l'invité obtienne un manifeste cohérent.
    async fn reshare_current(&self) {
        if self.resharing.swap(true, Ordering::SeqCst) {
            return;
        }
        let id = lock(&self.current_share).clone();
        if let Some(id) = id {
            if let Err(e) = self.share_instance(&id).await {
                tracing::warn!("recalcul du manifeste impossible : {e}");
            }
        }
        self.resharing.store(false, Ordering::SeqCst);
    }

    /// Partage l'instance (manifeste + fichiers) et expose le monde LAN `127.0.0.1:world_port` aux amis.
    /// `world_port == 0` : fichiers seulement.
    pub async fn host_start_sharing_impl(&self, instance_id: &str, world_port: u16) -> std::result::Result<(), String> {
        self.share_instance(instance_id).await?;
        // 0 : on ne referme pas un monde déjà détecté (le partage automatique démarre sans port).
        if world_port != 0 {
            self.tunnel.set_world_port(world_port);
        }
        Ok(())
    }

    pub fn host_stop_sharing_impl(&self) {
        self.share.set(None);
        // L'accès (invités, demandes acceptées, membres) ne survit pas à la partie ; les demandes en attente tombent.
        self.authz.access().clear();
        self.join_requests.cancel_all();
        let _ = self.manifest_srv.set(None);
        *lock(&self.current_share) = None;
        self.tunnel.set_world_port(0);
    }

    /// Instance dont le monde et le modpack sont partagés en ce moment (aucune une fois `host_stop_sharing` passé).
    pub fn shared_instance(&self) -> Option<String> {
        lock(&self.current_share).clone()
    }

    /// Invité : tunnel local vers le monde de l'ami (port `local_port` à donner à Minecraft).
    pub async fn join_tunnel(&self, friend_public_key: &str) -> std::result::Result<GuestTunnel, String> {
        let addr = self.addr_for(friend_public_key)?;
        GuestTunnel::connect(self.endpoint.clone(), addr).await.map_err(|e| match e.downcast_ref::<Reach>() {
            Some(r) => r.message().to_string(),
            None => format!("impossible de joindre le monde de l'ami : {}", net_err(e)),
        })
    }

    /// Ferme le tunnel invité ouvert, s'il existe.
    /// Émet `tunnel://state` `closed` s'il y en avait un, pour que l'interface retire son bandeau.
    pub async fn close_guest_tunnel(&self) {
        // Le relais d'état s'arrête d'abord : l'arrêt du tunnel ne doit pas produire un `reconnecting` parasite.
        if let Some(w) = lock(&self.tunnel_watch).take() {
            w.abort();
        }
        let t = self.guest_tunnel.lock().await.take();
        if let Some(t) = t {
            t.stop().await;
            (self.emit)("tunnel://state", serde_json::json!({ "state": "closed" }));
        }
    }
}

/// Durée maximale d'attente de l'ouverture du port sur la box.
const NET_TEST_WAIT: Duration = Duration::from_secs(5);

/// Pur : (IPv6 globale présente, IPv4 publique présente) parmi les adresses de l'endpoint. Une IPv4 publique portée
/// directement par l'appareil (sans NAT) est joignable comme une IPv6 ; un pare-feu peut encore la filtrer.
pub fn public_addr_flags(addrs: &[SocketAddr]) -> (bool, bool) {
    let has = |class: relay::AddrClass| addrs.iter().any(|a| relay::classify(a.ip()) == class);
    (has(relay::AddrClass::GlobalV6), has(relay::AddrClass::PublicV4))
}

impl IrohBackend {
    /// Ce qui rend l'appareil joignable sans aucun tiers : une adresse publique (IPv6 globale, IPv4 publique) ou un port
    /// ouvert sur la box.
    async fn net_test_impl(&self) -> NetTest {
        let ips: Vec<SocketAddr> = self.endpoint.addr().ip_addrs().copied().collect();
        let (ipv6, ipv4_public) = public_addr_flags(&ips);
        let deadline = tokio::time::Instant::now() + NET_TEST_WAIT;
        let port_mapped = loop {
            let mapped = self.portmap.as_ref().is_some_and(|p| p.external().is_some());
            if mapped || self.portmap.is_none() || tokio::time::Instant::now() >= deadline {
                break mapped;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        NetTest { ipv6, ipv4_public, port_mapped }
    }
}

impl IrohBackend {
    /// Ouvre le tunnel invité vers `key` ; `check_reach` : sonde d'abord la présence de l'ami (échec rapide et message clair).
    async fn open_tunnel_impl(&self, key: String, check_reach: bool) -> std::result::Result<u16, String> {
        self.close_guest_tunnel().await;
        if check_reach {
            self.ensure_reachable(&key).await?;
        }
        let t = self.join_tunnel(&key).await?;
        let port = t.local_port;
        // Événement `tunnel://state` `{state: "ok" | "reconnecting" | "lost", friend_public_key}` à chaque changement de liaison
        // (`closed` est émis par `close_guest_tunnel`).
        let (mut rx, emit) = (t.subscribe(), self.emit.clone());
        let handle = tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let state = *rx.borrow_and_update();
                emit("tunnel://state", serde_json::json!({ "state": state.as_str(), "friend_public_key": key }));
                if state == p2p_lib::tunnel::TunnelState::Lost {
                    break;
                }
            }
        });
        // Deux ouvertures concurrentes : la tâche de l'ancienne ne doit pas continuer d'émettre.
        if let Some(old) = lock(&self.tunnel_watch).replace(handle) {
            old.abort();
        }
        *self.guest_tunnel.lock().await = Some(t);
        Ok(port)
    }
}

impl P2pBackend for IrohBackend {
    fn net_test(&self) -> BoxFuture<'_, Result<NetTest, String>> {
        Box::pin(async move { Ok(self.net_test_impl().await) })
    }
    fn presence(&self, public_key: &str) -> Presence {
        let Some(k) = hex::decode(public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
            return Presence::Offline;
        };
        self.presence.snapshot().get(&k).copied().unwrap_or(Presence::Offline)
    }

    fn in_game(&self, public_key: &str) -> bool {
        hex::decode(public_key)
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .is_some_and(|k| self.presence.in_game(&k))
    }

    fn set_display_name(&self, name: &str) {
        let _ = self.friends_svc.set_name(name);
    }

    fn set_code_token(&self, token: friend_code::Token) {
        self.friends_svc.set_code_token(token);
    }

    fn recontact_friend(&self, public_key: String) {
        let Some(key) = hex::decode(&public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
            return;
        };
        // Sans attendre le prochain tour de sonde : l'endpoint cherche l'ami par sa clé (DHT) s'il ne répond pas aux
        // adresses mémorisées, et l'ami redevient « en ligne » dès qu'il répond.
        let presence = self.presence.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                presence.probe_now(key).await;
            });
        }
    }

    fn send_request(
        &self,
        target: FriendCodePayload,
        my_name: String,
    ) -> BoxFuture<'_, std::result::Result<VerifyCode, String>> {
        Box::pin(async move {
            let _ = self.friends_svc.set_name(&my_name);
            self.friends_svc.send_request(&friend_code::encode(&target)).await.map_err(|e| user_msg(&e))
        })
    }

    fn send_invite(&self, public_key: String, msg: InviteMessage) -> BoxFuture<'_, std::result::Result<(), String>> {
        Box::pin(async move {
            self.ensure_reachable(&public_key).await?;
            let addr = self.addr_for(&public_key)?;
            p2p_send_invite(&self.endpoint, addr, &msg).await
        })
    }

    fn send_join_request(&self, public_key: String) -> BoxFuture<'_, std::result::Result<JoinAnswer, String>> {
        Box::pin(async move {
            self.ensure_reachable(&public_key).await?;
            let addr = self.addr_for(&public_key)?;
            p2p_send_join_request(&self.endpoint, addr).await
        })
    }

    fn answer_join_request(&self, public_key: &str, accept: bool) -> bool {
        let Some(key) = hex::decode(public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else { return false };
        self.join_requests.answer(&key, if accept { Decision::Accept } else { Decision::Refuse })
    }

    fn accept_request(&self, public_key: String) -> BoxFuture<'_, std::result::Result<Option<Friend>, String>> {
        Box::pin(async move {
            let f = self.friends_svc.accept(&public_key).await.map_err(|e| user_msg(&e))?;
            if let Some(k) = hex::decode(&f.public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) {
                let p = self.presence.clone();
                tokio::spawn(async move {
                    p.probe_now(k).await;
                });
            }
            Ok(Some(f))
        })
    }

    fn cancel_request(&self, public_key: &str) -> bool {
        self.friends_svc.cancel_request(public_key)
    }

    fn refuse_request(&self, public_key: String) -> BoxFuture<'_, std::result::Result<bool, String>> {
        Box::pin(async move {
            self.friends_svc.refuse(&public_key).await.map_err(|e| user_msg(&e))?;
            Ok(true)
        })
    }

    fn fetch_manifest(&self, key: String) -> BoxFuture<'_, std::result::Result<HostManifest, String>> {
        Box::pin(async move {
            self.ensure_reachable(&key).await?;
            let addr = self.addr_for(&key)?;
            let manifest = p2p_fetch_manifest(&self.endpoint, addr).await.map_err(|e| match e {
                Error::Other(m) => m,
                e => user_msg(&e),
            })?;
            // p2p ne transporte pas d'indication de l'hôte : voir `find_unknown_mods` (côté invité, après réception).
            Ok(HostManifest { manifest })
        })
    }

    fn fetch_group_manifest(
        &self,
        member: String,
        group: [u8; 16],
    ) -> BoxFuture<'_, std::result::Result<HostManifest, String>> {
        Box::pin(async move {
            let addr = self.addr_for(&member)?;
            let manifest = p2p_fetch_group_manifest(&self.endpoint, addr, group).await.map_err(|e| match e {
                Error::Other(m) => m,
                e => user_msg(&e),
            })?;
            Ok(HostManifest { manifest })
        })
    }

    fn find_unknown_from_manifest(&self, files: Vec<ManifestFile>) -> BoxFuture<'_, UnknownReport> {
        (self.opts.manifest_unknown_finder)(files)
    }

    fn find_unknown_mods(&self, files: Vec<ManifestFile>, game_dir: PathBuf) -> BoxFuture<'_, Vec<String>> {
        (self.opts.unknown_finder)(files, game_dir)
    }

    fn receive_files(
        &self,
        key: String,
        transfer_id: String,
        plan: Plan,
        progress: ProgressFn,
        control: Arc<TransferControl>,
    ) -> BoxFuture<'_, std::result::Result<(), Error>> {
        Box::pin(async move {
            let addr = self.addr_for(&key).map_err(Error::Invalid)?;
            let peer = self.transport.add_peer(addr);
            let activity = Arc::new(Activity::new());
            activity.touch();
            let (peers, transport, pkey) = (self.peers.clone(), self.transport.clone(), key.clone());
            let refresh: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                let stored = lock(&peers).get(&pkey).cloned();
                if let Some(a) = stored {
                    transport.add_peer(a);
                }
            });
            let fetcher = Arc::new(Fetcher {
                inner: self.transport.clone(),
                cut_at: self.cut_at.clone(),
                calls: AtomicUsize::new(0),
                activity: activity.clone(),
                stall_retry: self.opts.stall_retry,
                refresh,
                dirty: std::sync::atomic::AtomicBool::new(false),
            });
            let mut cfg = self.opts.resume.clone();
            cfg.opts = RecvOptions { ..cfg.opts };
            let rr = Arc::new(ResumableReceive::recover(
                &transfer_id,
                plan,
                &peer,
                fetcher,
                &self.store_root,
                self.store.clone(),
                cfg,
            )?);
            let r2 = rr.clone();
            control.set_hook(Box::new(move |c| match c {
                Cmd::Pause => r2.pause(),
                Cmd::Resume => r2.resume(),
                Cmd::Cancel => r2.cancel(),
            }));
            let (a2, r3, c2) = (activity.clone(), rr.clone(), control.clone());
            let touch = {
                let a = activity.clone();
                move |p: TransferProgress| {
                    a.touch();
                    progress(p)
                }
            };
            let inactivity = self.opts.inactivity;
            let poll = (inactivity / 4).clamp(Duration::from_millis(50), Duration::from_secs(1));
            let res = run_with_watchdog(
                async { rr.run(&touch).await.map(|_| ()) },
                &a2,
                || c2.is_paused(),
                || r3.cancel(),
                inactivity,
                poll,
                WATCHDOG_GRACE,
            )
            .await;
            self.transport.close_peer(&peer);
            res
        })
    }

    fn host_start_sharing(
        &self,
        instance_id: String,
        world_port: u16,
    ) -> BoxFuture<'_, std::result::Result<(), String>> {
        Box::pin(async move { self.host_start_sharing_impl(&instance_id, world_port).await })
    }

    fn host_stop_sharing(&self) {
        self.host_stop_sharing_impl();
    }

    fn host_set_world_port(&self, port: u16) {
        self.tunnel.set_world_port(port);
    }

    fn host_cancel_join_requests(&self) {
        self.join_requests.cancel_all();
    }

    fn join_open_tunnel(&self, key: String) -> BoxFuture<'_, std::result::Result<u16, String>> {
        Box::pin(async move { self.open_tunnel_impl(key, true).await })
    }

    fn hearth_open_tunnel(&self, key: String) -> BoxFuture<'_, std::result::Result<u16, String>> {
        // Un membre du groupe n'est pas forcément notre ami : pas de sonde de présence, le tunnel dit lui-même s'il est refusé.
        Box::pin(async move { self.open_tunnel_impl(key, false).await })
    }

    fn join_close_tunnel(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move { self.close_guest_tunnel().await })
    }

    fn test_cut_guest_connection(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            match self.guest_tunnel.lock().await.as_ref() {
                Some(t) => {
                    t.force_drop_connection();
                    true
                }
                None => false,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[tokio::test]
    async fn transfert_fige_passe_en_echec_francais() {
        let act = Activity::new();
        act.touch();
        let cancelled = AtomicBool::new(false);
        // Futur qui ne finit jamais (hôte muet) et ignore même l'annulation : la grâce prend le relais.
        let r: CoreResult<()> = run_with_watchdog(
            std::future::pending(),
            &act,
            || false,
            || cancelled.store(true, Ordering::SeqCst),
            MS(120),
            MS(20),
            MS(100),
        )
        .await;
        assert!(cancelled.load(Ordering::SeqCst), "annulation demandée");
        let msg = match r {
            Err(Error::Other(m)) => m,
            other => panic!("{other:?}"),
        };
        assert!(msg.contains("figé") && msg.contains("réessayez"), "{msg}");
    }

    #[tokio::test]
    async fn annulation_d_inactivite_remplace_l_erreur_annule() {
        let act = Activity::new();
        let flag = Arc::new(AtomicBool::new(false));
        let f2 = flag.clone();
        let fut = async move {
            while !f2.load(Ordering::SeqCst) {
                tokio::time::sleep(MS(5)).await;
            }
            Err::<(), _>(Error::Cancelled)
        };
        let r = run_with_watchdog(fut, &act, || false, || flag.store(true, Ordering::SeqCst), MS(60), MS(10), MS(500))
            .await;
        assert!(matches!(r, Err(Error::Other(ref m)) if m.contains("figé")), "{r:?}");
    }

    #[tokio::test]
    async fn pas_d_echec_si_actif_en_pause_ou_termine() {
        // Terminé avant le délai : résultat inchangé.
        let act = Activity::new();
        let r = run_with_watchdog(async { Ok::<_, Error>(7) }, &act, || false, || {}, MS(50), MS(10), MS(50)).await;
        assert_eq!(r.unwrap(), 7);
        // En pause plus longtemps que le délai : aucun échec.
        let act = Activity::new();
        let fut = async {
            tokio::time::sleep(MS(200)).await;
            Ok::<_, Error>(1)
        };
        let r =
            run_with_watchdog(fut, &act, || true, || panic!("pas d'annulation en pause"), MS(60), MS(10), MS(50)).await;
        assert_eq!(r.unwrap(), 1);
        // Activité régulière : pas d'échec.
        let act = Arc::new(Activity::new());
        let a2 = act.clone();
        let fut = async move {
            for _ in 0..10 {
                tokio::time::sleep(MS(20)).await;
                a2.touch();
            }
            Ok::<_, Error>(2)
        };
        let r = run_with_watchdog(fut, &act, || false, || panic!("actif"), MS(100), MS(10), MS(50)).await;
        assert_eq!(r.unwrap(), 2);
    }

    #[test]
    fn fusion_d_adresses_observees() {
        let id = SecretKey::from_bytes(&[9u8; 32]).public();
        let ip = |n: u16| -> SocketAddr { format!("10.0.0.{n}:{n}").parse().unwrap() };
        // Une observation ne remplace pas les IP connues : union, la plus récente en tête.
        assert_eq!(merge_ips(&[ip(1), ip(2)], &[ip(3)]), vec![ip(3), ip(1), ip(2)]);
        // Observation sans IP : IP conservées. Sans ancien : tel quel. Doublons écartés, l'observée remonte en tête.
        assert_eq!(merge_ips(&[ip(1), ip(2)], &[]), vec![ip(1), ip(2)]);
        assert_eq!(merge_ips(&[], &[ip(1)]), vec![ip(1)]);
        assert_eq!(merge_ips(&[ip(1), ip(2)], &[ip(2)]), vec![ip(2), ip(1)]);
        // Borne : les plus anciennes sortent en premier.
        let many: Vec<SocketAddr> = (1..=8).map(ip).collect();
        let m = merge_ips(&many, &[ip(9)]);
        assert_eq!(m.len(), p2p_lib::friends_db::MAX_PEER_ADDRS);
        assert_eq!(m[0], ip(9));
        assert!(!m.contains(&ip(8)), "la plus ancienne est sortie");
        // Aucun relais dans l'adresse reconstruite, même si l'observation en portait un (#55).
        let relay: iroh::RelayUrl = "https://relay.example./".parse().unwrap();
        let observed = addr_of_ips(id, &[ip(1)]).with_relay_url(relay);
        assert_eq!(
            addr_of_ips(observed.id, &merge_ips(&[], &observed.ip_addrs().copied().collect::<Vec<_>>()))
                .relay_urls()
                .count(),
            0
        );
        // Aller-retour base : l'ordre de récence et les IP sont restitués, jamais le relais (aucun relais contacté, même
        // un ancien relais n0 mémorisé) ; valeurs illisibles ignorées.
        let key = hex::encode(id.as_bytes());
        let ordered = [ip(3), ip(1), ip(2)];
        let stored = to_peer_addr(&ordered);
        assert!(stored.relay.is_none(), "plus de relais écrit en base");
        assert_eq!(stored.addrs, ["10.0.0.3:3", "10.0.0.1:1", "10.0.0.2:2"], "ordre de récence conservé");
        assert_eq!(addr_from_stored(&key, &stored).unwrap(), addr_of_ips(id, &ordered));
        let legacy =
            PeerAddr { relay: Some("https://euc1-1.relay.n0.iroh.link./".into()), addrs: vec![ip(1).to_string()] };
        assert_eq!(
            addr_from_stored(&key, &legacy).unwrap().relay_urls().count(),
            0,
            "relais mémorisé par une ancienne version ignoré"
        );
        let junk = PeerAddr { relay: Some("pas une url".into()), addrs: vec!["x".into()] };
        assert_eq!(addr_from_stored(&key, &junk).unwrap(), EndpointAddr::new(id));
        assert!(addr_from_stored("zz", &junk).is_none());
    }

    #[test]
    fn adresses_publiques_detectees() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert_eq!(public_addr_flags(&[a("[2a01:e0a:1:2::3]:4000")]), (true, false));
        assert_eq!(public_addr_flags(&[a("192.168.1.2:1"), a("[2001:db8::1]:1")]), (true, false));
        // IPv4 publique directe, sans NAT : joignable aussi.
        assert_eq!(public_addr_flags(&[a("93.184.216.34:1"), a("192.168.1.2:1")]), (false, true));
        for local in [
            "[::1]:1",
            "[fe80::1]:1",
            "[fd12:3456::1]:1",
            "[ff02::1]:1",
            "192.168.1.2:1",
            "100.64.1.2:1",
            "169.254.1.2:1",
            "127.0.0.1:1",
        ] {
            assert_eq!(public_addr_flags(&[a(local)]), (false, false), "{local}");
        }
        assert_eq!(public_addr_flags(&[]), (false, false));
    }

    #[test]
    fn delais_par_defaut_coherents() {
        assert!(DEFAULT_STALL_RETRY < DEFAULT_INACTIVITY);
        assert!(inactivity_message(Duration::from_secs(60)).contains("60 s"));
        let o = IrohOptions::default();
        assert_eq!((o.inactivity, o.stall_retry), (DEFAULT_INACTIVITY, DEFAULT_STALL_RETRY));
    }
}
