//! Service de présence : démarrage, sondes périodiques et arrêt.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use core_lib::types::Presence;
use iroh::{Endpoint, EndpointAddr};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinHandle;

use super::addr::{AddrSink, SharedSink};
use super::handler::PresenceHandler;
use super::ping::iroh_ping;
use super::state::Inner;
use super::{EventSink, FriendLookup, InGameSlot, InGameSource, PeerKey, PingFn, PresenceConfig};

/// Service de présence : sonde périodique des amis + état courant.
pub struct PresenceService {
    pub(super) inner: Arc<Inner>,
    pub(super) addrs: Arc<Mutex<HashMap<PeerKey, EndpointAddr>>>,
    pub(super) sink: SharedSink,
    pub(super) in_game: InGameSlot,
    pub(super) stop: watch::Sender<bool>,
    pub(super) task: Mutex<Option<JoinHandle<()>>>,
    /// Utilisé par `Drop` : évite d'attendre une tâche déjà arrêtée.
    pub(super) stopped: AtomicBool,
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

    pub(super) fn start_with(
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
