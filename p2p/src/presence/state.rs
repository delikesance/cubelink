//! État interne de la sonde : état par ami, compteurs et diffusion des changements.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use core_lib::types::Presence;
use futures_util::stream::{self, StreamExt};
use tokio::sync::Semaphore;

use super::{EventSink, FriendLookup, PeerKey, PingFn, PresenceConfig, PresenceEvent};

#[derive(Debug, Clone, Copy)]
pub(super) struct PeerState {
    pub(super) presence: Presence,
    pub(super) in_game: bool,
    pub(super) failures: u32,
}

pub(super) struct Inner {
    pub(super) pinger: PingFn,
    pub(super) friends: Arc<dyn FriendLookup>,
    pub(super) sink: EventSink,
    pub(super) cfg: PresenceConfig,
    pub(super) permits: Semaphore,
    pub(super) states: Mutex<HashMap<PeerKey, PeerState>>,
}

impl Inner {
    /// Sonde un ami (concurrence bornée) et met à jour son état.
    pub(super) async fn probe(&self, key: PeerKey) -> Presence {
        let reply = {
            let Ok(_permit) = self.permits.acquire().await else { return self.current(&key) };
            tokio::time::timeout(self.cfg.timeout, (self.pinger)(key)).await.ok().flatten()
        };
        self.record(key, reply)
    }

    pub(super) fn current(&self, key: &PeerKey) -> Presence {
        self.lock().get(key).map_or(Presence::Offline, |s| s.presence)
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PeerKey, PeerState>> {
        crate::util::lock(&self.states)
    }

    pub(super) fn in_game(&self, key: &PeerKey) -> bool {
        self.lock().get(key).is_some_and(|s| s.in_game)
    }

    /// Applique un résultat de sonde (`None` : pas de réponse) ; émet un événement uniquement si la présence ou
    /// « en jeu » change.
    pub(super) fn record(&self, key: PeerKey, reply: Option<bool>) -> Presence {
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
    pub(super) async fn round(&self) {
        let keys = self.friends.friend_keys();
        self.lock().retain(|k, _| keys.contains(k));
        stream::iter(keys)
            .map(|k| self.probe(k))
            .buffer_unordered(self.cfg.max_concurrent.max(1))
            .for_each(|_| async {})
            .await;
    }
}
