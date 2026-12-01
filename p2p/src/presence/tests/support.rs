//! Amis simulés et configuration rapide pour les tests de présence.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::presence::{EventSink, FriendLookup, PeerKey, PingFn, PresenceConfig, PresenceEvent, PresenceService};

pub(super) struct Friends(Mutex<Vec<PeerKey>>);

impl Friends {
    pub(super) fn new(keys: Vec<PeerKey>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(keys)))
    }
}

impl FriendLookup for Friends {
    fn friend_keys(&self) -> Vec<PeerKey> {
        self.0.lock().unwrap().clone()
    }
    fn is_friend(&self, key: &PeerKey) -> bool {
        self.0.lock().unwrap().contains(key)
    }
}

pub(super) fn key(n: u8) -> PeerKey {
    [n; 32]
}

pub(super) fn collector() -> (EventSink, Arc<Mutex<Vec<PresenceEvent>>>) {
    let events: Arc<Mutex<Vec<PresenceEvent>>> = Arc::default();
    let e2 = Arc::clone(&events);
    (Arc::new(move |e| e2.lock().unwrap().push(e)), events)
}

pub(super) fn fast_cfg() -> PresenceConfig {
    PresenceConfig {
        interval: Duration::from_secs(3600),
        // Large : en CI, nextest fait tourner d'autres binaires de test en même temps (charge CPU), et une sonde
        // locale à 500 ms y échouait parfois. Un pair arrêté coûte deux délais, soit quelques secondes de test.
        timeout: Duration::from_secs(2),
        failures_to_offline: 2,
        max_concurrent: 8,
    }
}

pub(super) fn fake(
    pinger: PingFn,
    friends: Arc<dyn FriendLookup>,
    sink: EventSink,
    cfg: PresenceConfig,
) -> PresenceService {
    PresenceService::start_with(pinger, friends, sink, cfg, Arc::default(), Arc::default())
}
