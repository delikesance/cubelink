//! État partagé du service d'amis : demandes en cours, réservations par pair et leurs gardes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use core_lib::types::Result;
use tokio::sync::{oneshot, Semaphore};

use super::{EventSink, FriendConfig};
use crate::friend_code;
use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::presence::AddrSink;
use crate::util::lock;

pub(super) struct Decision {
    pub(super) accept: bool,
    pub(super) reply: oneshot::Sender<Result<()>>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) active: HashSet<String>,
    pub(super) pending: HashMap<String, oneshot::Sender<Decision>>,
    pub(super) attempts: HashMap<String, VecDeque<Instant>>,
    pub(super) seen: HashMap<[u8; 32], Instant>,
    pub(super) outgoing: HashMap<String, Outgoing>,
    /// Compteur des demandes sortantes : distingue une demande de sa remplaçante au même pair.
    pub(super) next_out: u64,
}

/// Demande sortante en cours : sa génération, et de quoi l'annuler quand elle attend la décision.
#[derive(Default)]
pub(super) struct Outgoing {
    pub(super) id: u64,
    pub(super) cancel: Option<oneshot::Sender<()>>,
    /// La connexion vers l'ami a abouti (voir [`crate::friend_crossing`]).
    pub(super) connected: bool,
    /// L'ami nous a envoyé sa demande au même moment et c'est la sienne qui est gardée.
    pub(super) superseded: bool,
}

pub(super) struct Shared {
    pub(super) identity: Arc<Identity>,
    pub(super) db: Arc<FriendsDb>,
    pub(super) sink: EventSink,
    pub(super) cfg: FriendConfig,
    pub(super) me: [u8; 32],
    pub(super) name: Mutex<String>,
    pub(super) state: Mutex<State>,
    pub(super) handshakes: Arc<Semaphore>,
    /// Jeton courant du code ami : seules les nouvelles demandes qui le portent sont admises.
    pub(super) token: Mutex<friend_code::Token>,
    /// Reçoit l'adresse (relais + IP) du demandeur dont la demande vient d'être acceptée.
    pub(super) addr_sink: Mutex<Option<AddrSink>>,
}

/// Réservation d'un « état par pair » ; libérée à la fin (RAII).
pub(super) struct Admission {
    pub(super) shared: Arc<Shared>,
    pub(super) peer: String,
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut st = lock(&self.shared.state);
        st.active.remove(&self.peer);
        st.pending.remove(&self.peer);
    }
}

pub(super) struct OutGuard {
    pub(super) shared: Arc<Shared>,
    pub(super) peer: String,
    pub(super) id: u64,
}

impl Drop for OutGuard {
    fn drop(&mut self) {
        // Ne retire que sa propre demande : après une annulation, le pair peut déjà avoir une remplaçante.
        let mut st = lock(&self.shared.state);
        if st.outgoing.get(&self.peer).is_some_and(|o| o.id == self.id) {
            st.outgoing.remove(&self.peer);
        }
    }
}
