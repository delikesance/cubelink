//! Tâche N8 : présence des amis par ping direct sur l'ALPN `cubelink/presence/1`.
//!
//! Protocole minuscule et sans donnée personnelle : le client ouvre un flux bidirectionnel et envoie
//! `PING` (4 octets) ; l'ami répond `PONG` + version (5 octets), puis UN octet d'indicateurs facultatif (bit 0 : « un jeu
//! tourne chez lui »). Compatibilité : une ancienne version lit exactement 5 octets et ignore le suivant ; une nouvelle version
//! qui ne reçoit pas cet octet (ancien ami) le lit comme « pas en jeu ». Le serveur ne répond qu'aux amis acceptés ; pour les
//! autres il ferme la connexion aussitôt, sans un octet de réponse.
//!
//! Limite iroh : la poignée de main QUIC a lieu avant notre code, donc un inconnu qui sait dialer la
//! clé voit l'établissement de la connexion ; il n'apprend rien de plus (aucun message, aucune donnée).
//!
//! Intégration : le serveur est un `ProtocolHandler` (`PresenceService::handler`) à enregistrer dans
//! le `Router` de l'application sous `PRESENCE_ALPN` (un seul routeur par endpoint). Le client
//! (sonde périodique) utilise l'endpoint passé à `start`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::types::Presence;
use futures_util::future::BoxFuture;
use futures_util::stream::{self, StreamExt};
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr, EndpointId, TransportAddr};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinHandle;

use crate::friends_db::FriendsDb;
use crate::reach::Reach;

/// ALPN du protocole de présence.
pub const PRESENCE_ALPN: &[u8] = b"cubelink/presence/1";

const PING: &[u8; 4] = b"PING";
const PONG: &[u8; 5] = b"PONG\x01";
/// Bit 0 de l'octet d'indicateurs qui suit `PONG` : un jeu tourne chez l'ami.
const FLAG_IN_GAME: u8 = 1;
/// Délai maximal laissé à un pair pour envoyer son ping / fermer la connexion côté serveur.
const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Clé publique brute (ed25519, 32 octets).
pub type PeerKey = [u8; 32];

/// Source de la liste d'amis acceptés.
pub trait FriendLookup: Send + Sync {
    fn friend_keys(&self) -> Vec<PeerKey>;
    fn is_friend(&self, key: &PeerKey) -> bool;
}

impl FriendLookup for FriendsDb {
    fn friend_keys(&self) -> Vec<PeerKey> {
        let Ok(list) = self.list_friends() else { return Vec::new() };
        list.iter().filter_map(|f| decode_key(&f.public_key)).collect()
    }

    fn is_friend(&self, key: &PeerKey) -> bool {
        FriendsDb::is_friend(self, &hex::encode(key)).unwrap_or(false)
    }
}

fn decode_key(hex_key: &str) -> Option<PeerKey> {
    hex::decode(hex_key).ok()?.try_into().ok()
}

/// Changement d'état de présence d'un ami.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresenceEvent {
    pub public_key: PeerKey,
    pub presence: Presence,
    /// Un jeu tourne chez l'ami (toujours faux hors ligne, et pour un ami d'une ancienne version).
    pub in_game: bool,
}

/// Destinataire des événements (appelé de façon synchrone, ne doit pas bloquer).
pub type EventSink = Arc<dyn Fn(PresenceEvent) + Send + Sync>;

/// Réglages de la sonde.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresenceConfig {
    /// Intervalle moyen entre deux tours (gigue de +/- 20 %).
    pub interval: Duration,
    /// Délai d'attente d'une sonde.
    pub timeout: Duration,
    /// Échecs consécutifs avant de passer « hors ligne ».
    pub failures_to_offline: u32,
    /// Sondes simultanées maximales.
    pub max_concurrent: usize,
}

impl Default for PresenceConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            timeout: Duration::from_secs(5),
            failures_to_offline: 2,
            max_concurrent: 8,
        }
    }
}

/// Reçoit l'adresse observée d'un ami (relais + IP des chemins de la connexion) après une sonde réussie
/// ou une connexion entrante d'un ami. Appelé de façon synchrone : ne doit pas bloquer.
pub type AddrSink = Arc<dyn Fn(EndpointAddr) + Send + Sync>;

type SharedSink = Arc<Mutex<Option<AddrSink>>>;

fn notify(slot: &SharedSink, addr: EndpointAddr) {
    let sink = crate::util::lock(slot).clone();
    if let Some(s) = sink {
        s(addr);
    }
}

/// Adresse de l'ami telle que vue par la connexion : relais et IP de tous les chemins connus.
pub fn observed_addr(conn: &Connection) -> EndpointAddr {
    let mut addr = EndpointAddr::new(conn.remote_id());
    for p in conn.paths().iter() {
        match p.remote_addr() {
            TransportAddr::Relay(u) => addr = addr.with_relay_url(u.clone()),
            TransportAddr::Ip(sa) => addr = addr.with_ip_addr(*sa),
            _ => {}
        }
    }
    addr
}

/// Sonde d'un ami : `None` = pas de réponse, `Some(en_jeu)` = il a répondu.
type PingFn = Arc<dyn Fn(PeerKey) -> BoxFuture<'static, Option<bool>> + Send + Sync>;

/// Dit au serveur si un jeu tourne ici (relu à chaque `PING`).
pub type InGameSource = Arc<dyn Fn() -> bool + Send + Sync>;
type InGameSlot = Arc<Mutex<Option<InGameSource>>>;

#[derive(Debug, Clone, Copy)]
struct PeerState {
    presence: Presence,
    in_game: bool,
    failures: u32,
}

struct Inner {
    pinger: PingFn,
    friends: Arc<dyn FriendLookup>,
    sink: EventSink,
    cfg: PresenceConfig,
    permits: Semaphore,
    states: Mutex<HashMap<PeerKey, PeerState>>,
}

impl Inner {
    /// Sonde un ami (concurrence bornée) et met à jour son état.
    async fn probe(&self, key: PeerKey) -> Presence {
        let reply = {
            let Ok(_permit) = self.permits.acquire().await else { return self.current(&key) };
            tokio::time::timeout(self.cfg.timeout, (self.pinger)(key)).await.ok().flatten()
        };
        self.record(key, reply)
    }

    fn current(&self, key: &PeerKey) -> Presence {
        self.lock().get(key).map_or(Presence::Offline, |s| s.presence)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PeerKey, PeerState>> {
        crate::util::lock(&self.states)
    }

    fn in_game(&self, key: &PeerKey) -> bool {
        self.lock().get(key).is_some_and(|s| s.in_game)
    }

    /// Applique un résultat de sonde (`None` : pas de réponse) ; émet un événement uniquement si la présence ou
    /// « en jeu » change.
    fn record(&self, key: PeerKey, reply: Option<bool>) -> Presence {
        let (now, in_game, changed) = {
            let mut states = self.lock();
            let st =
                states.entry(key).or_insert(PeerState { presence: Presence::Offline, in_game: false, failures: 0 });
            let (before, game_before) = (st.presence, st.in_game);
            match reply {
                Some(in_game) => {
                    st.failures = 0;
                    st.presence = Presence::Online;
                    st.in_game = in_game;
                }
                None => {
                    st.failures = st.failures.saturating_add(1);
                    if st.failures >= self.cfg.failures_to_offline {
                        st.presence = Presence::Offline;
                        st.in_game = false;
                    }
                }
            }
            (st.presence, st.in_game, st.presence != before || st.in_game != game_before)
        };
        if changed {
            (self.sink)(PresenceEvent { public_key: key, presence: now, in_game });
        }
        now
    }

    /// Un tour : sonde tous les amis (au plus `max_concurrent` à la fois) et oublie les non-amis.
    async fn round(&self) {
        let keys = self.friends.friend_keys();
        self.lock().retain(|k, _| keys.contains(k));
        stream::iter(keys)
            .map(|k| self.probe(k))
            .buffer_unordered(self.cfg.max_concurrent.max(1))
            .for_each(|_| async {})
            .await;
    }
}

/// Service de présence : sonde périodique des amis + état courant.
pub struct PresenceService {
    inner: Arc<Inner>,
    addrs: Arc<Mutex<HashMap<PeerKey, EndpointAddr>>>,
    sink: SharedSink,
    in_game: InGameSlot,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
    /// Utilisé par `Drop` : évite d'attendre une tâche déjà arrêtée.
    stopped: AtomicBool,
}

impl PresenceService {
    /// Démarre la sonde avec les réglages par défaut.
    pub fn start(endpoint: Endpoint, friends: Arc<dyn FriendLookup>, sink: EventSink) -> Self {
        Self::start_with_config(endpoint, friends, sink, PresenceConfig::default())
    }

    pub fn start_with_config(
        endpoint: Endpoint,
        friends: Arc<dyn FriendLookup>,
        sink: EventSink,
        cfg: PresenceConfig,
    ) -> Self {
        Self::start_with_addrs(endpoint, friends, sink, cfg, Vec::new())
    }

    /// Comme `start_with_config`, avec des adresses déjà connues (rechargées depuis la base) disponibles
    /// dès le premier tour de sonde : sans elles, un ami n'est joignable que par sa clé nue.
    pub fn start_with_addrs(
        endpoint: Endpoint,
        friends: Arc<dyn FriendLookup>,
        sink: EventSink,
        cfg: PresenceConfig,
        initial: Vec<EndpointAddr>,
    ) -> Self {
        let addrs: Arc<Mutex<HashMap<PeerKey, EndpointAddr>>> =
            Arc::new(Mutex::new(initial.into_iter().map(|a| (*a.id.as_bytes(), a)).collect()));
        let addrs2 = Arc::clone(&addrs);
        let slot: SharedSink = Arc::default();
        let slot2 = Arc::clone(&slot);
        let pinger: PingFn = Arc::new(move |key| {
            let endpoint = endpoint.clone();
            let hint = crate::util::lock(&addrs2).get(&key).cloned();
            let slot = Arc::clone(&slot2);
            Box::pin(async move { iroh_ping(&endpoint, key, hint, &slot).await })
        });
        Self::start_with(pinger, friends, sink, cfg, addrs, slot)
    }

    fn start_with(
        pinger: PingFn,
        friends: Arc<dyn FriendLookup>,
        sink: EventSink,
        cfg: PresenceConfig,
        addrs: Arc<Mutex<HashMap<PeerKey, EndpointAddr>>>,
        sink_slot: SharedSink,
    ) -> Self {
        let inner = Arc::new(Inner {
            pinger,
            friends,
            sink,
            cfg,
            permits: Semaphore::new(cfg.max_concurrent.max(1)),
            states: Mutex::new(HashMap::new()),
        });
        let (stop, mut stop_rx) = watch::channel(false);
        let task_inner = Arc::clone(&inner);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.wait_for(|s| *s) => break,
                    _ = task_inner.round() => {}
                }
                let jitter = rand::random_range(0.8..1.2);
                let wait = task_inner.cfg.interval.mul_f64(jitter);
                tokio::select! {
                    _ = stop_rx.wait_for(|s| *s) => break,
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        });
        Self {
            inner,
            addrs,
            sink: sink_slot,
            in_game: Arc::default(),
            stop,
            task: Mutex::new(Some(task)),
            stopped: AtomicBool::new(false),
        }
    }

    /// Indique comment joindre un ami (sans découverte réseau, p. ex. adresses directes).
    pub fn add_addr(&self, addr: EndpointAddr) {
        crate::util::lock(&self.addrs).insert(*addr.id.as_bytes(), addr);
    }

    /// Destinataire des adresses observées (sonde réussie, connexion entrante d'un ami) : à persister.
    pub fn set_addr_sink(&self, sink: AddrSink) {
        *crate::util::lock(&self.sink) = Some(sink);
    }

    /// Dit si un jeu tourne ici : annoncé aux amis dans la réponse à chaque `PING` (sans source : « pas en jeu »).
    pub fn set_in_game_source(&self, source: InGameSource) {
        *crate::util::lock(&self.in_game) = Some(source);
    }

    /// Un jeu tourne-t-il chez cet ami (d'après sa dernière réponse) ?
    pub fn in_game(&self, key: &PeerKey) -> bool {
        self.inner.in_game(key)
    }

    /// Serveur : à enregistrer dans le `Router` sous `PRESENCE_ALPN`.
    pub fn handler(&self) -> PresenceHandler {
        PresenceHandler {
            friends: Arc::clone(&self.inner.friends),
            sink: Arc::clone(&self.sink),
            in_game: Arc::clone(&self.in_game),
        }
    }

    /// Présence de chaque ami (hors ligne tant qu'aucune sonde n'a réussi).
    pub fn snapshot(&self) -> HashMap<PeerKey, Presence> {
        let states = self.inner.lock();
        self.inner
            .friends
            .friend_keys()
            .into_iter()
            .map(|k| (k, states.get(&k).map_or(Presence::Offline, |s| s.presence)))
            .collect()
    }

    /// Sonde immédiatement un ami (soumis à la même limite de concurrence) et renvoie son état.
    pub async fn probe_now(&self, key: PeerKey) -> Presence {
        self.inner.probe(key).await
    }

    /// Sonde tous les amis maintenant (un tour complet).
    pub async fn probe_all(&self) {
        self.inner.round().await;
    }

    /// Arrêt propre : la tâche de fond est terminée à son retour.
    pub async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let _ = self.stop.send(true);
        let task = crate::util::lock(&self.task).take();
        if let Some(t) = task {
            let _ = t.await;
        }
    }
}

impl Drop for PresenceService {
    fn drop(&mut self) {
        if !self.stopped.load(Ordering::SeqCst) {
            if let Some(t) = crate::util::lock(&self.task).take() {
                t.abort();
            }
        }
    }
}

/// Sonde réelle : connexion iroh, `PING`, attente de `PONG`.
async fn iroh_ping(endpoint: &Endpoint, key: PeerKey, hint: Option<EndpointAddr>, slot: &SharedSink) -> Option<bool> {
    match ping_status(endpoint, key, hint).await {
        Ok((addr, in_game)) => {
            notify(slot, addr);
            Some(in_game)
        }
        Err(_) => None,
    }
}

/// Sonde un ami et dit POURQUOI il ne répond pas : `Offline` (injoignable) ou `NotFriend` (il nous a refusé).
/// En cas de succès, renvoie l'adresse observée de l'ami (à mémoriser). Sans délai propre : l'appelant borne.
pub async fn ping_reach(endpoint: &Endpoint, key: PeerKey, hint: Option<EndpointAddr>) -> Result<EndpointAddr, Reach> {
    ping_status(endpoint, key, hint).await.map(|(addr, _)| addr)
}

/// Comme [`ping_reach`], avec en plus « un jeu tourne chez l'ami » (faux pour une ancienne version, qui n'envoie pas l'octet).
pub async fn ping_status(
    endpoint: &Endpoint,
    key: PeerKey,
    hint: Option<EndpointAddr>,
) -> Result<(EndpointAddr, bool), Reach> {
    let addr = match hint {
        Some(a) => a,
        None => match EndpointId::from_bytes(&key) {
            Ok(id) => id.into(),
            Err(_) => return Err(Reach::Offline),
        },
    };
    let Ok(conn) = endpoint.connect(addr, PRESENCE_ALPN).await else { return Err(Reach::Offline) };
    let reply = async {
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        send.write_all(PING).await.ok()?;
        send.finish().ok()?;
        let mut buf = [0u8; 5];
        recv.read_exact(&mut buf).await.ok()?;
        if &buf != PONG {
            return None;
        }
        // Octet d'indicateurs : absent chez une ancienne version (le flux se termine), lu alors comme « pas en jeu ».
        let mut flags = [0u8; 1];
        let in_game = recv.read_exact(&mut flags).await.is_ok() && flags[0] & FLAG_IN_GAME != 0;
        Some(in_game)
    }
    .await;
    let ok = reply.is_some();
    let observed = observed_addr(&conn);
    let reason = if ok { None } else { Reach::from_conn_settled(&conn).await };
    conn.close(0u32.into(), b"");
    if let Some(in_game) = reply {
        Ok((observed, in_game))
    } else {
        Err(reason.unwrap_or(Reach::Offline))
    }
}

/// Côté serveur : répond `PONG` aux seuls amis acceptés.
#[derive(Clone)]
pub struct PresenceHandler {
    friends: Arc<dyn FriendLookup>,
    sink: SharedSink,
    in_game: InGameSlot,
}

impl std::fmt::Debug for PresenceHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PresenceHandler")
    }
}

impl ProtocolHandler for PresenceHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let key: PeerKey = *conn.remote_id().as_bytes();
        if !self.friends.is_friend(&key) {
            conn.close(1u32.into(), b"");
            return Ok(());
        }
        // Un ami nous joint : son adresse du moment est la meilleure qu'on ait.
        notify(&self.sink, observed_addr(&conn));
        let served = async {
            let (mut send, mut recv) = conn.accept_bi().await.ok()?;
            let mut buf = [0u8; 4];
            recv.read_exact(&mut buf).await.ok()?;
            if &buf != PING {
                return None;
            }
            let in_game = crate::util::lock(&self.in_game).as_ref().is_some_and(|f| f());
            send.write_all(PONG).await.ok()?;
            send.write_all(&[if in_game { FLAG_IN_GAME } else { 0 }]).await.ok()?;
            send.finish().ok()?;
            // Laisse au client le temps de lire la réponse avant de fermer.
            let _ = tokio::time::timeout(SERVER_IO_TIMEOUT, conn.closed()).await;
            Some(())
        };
        if tokio::time::timeout(SERVER_IO_TIMEOUT * 2, served).await.is_err() {
            conn.close(2u32.into(), b"");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
