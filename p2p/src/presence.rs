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

mod addr;
mod handler;
mod ping;
mod service;
mod state;
#[cfg(test)]
mod tests;

pub use addr::{observed_addr, AddrSink};
pub use handler::PresenceHandler;
pub use ping::{ping_reach, ping_status};
pub use service::PresenceService;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::types::Presence;
use futures_util::future::BoxFuture;

use crate::friends_db::FriendsDb;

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

/// Sonde d'un ami : `None` = pas de réponse, `Some(en_jeu)` = il a répondu.
type PingFn = Arc<dyn Fn(PeerKey) -> BoxFuture<'static, Option<bool>> + Send + Sync>;

/// Dit au serveur si un jeu tourne ici (relu à chaque `PING`).
pub type InGameSource = Arc<dyn Fn() -> bool + Send + Sync>;
type InGameSlot = Arc<Mutex<Option<InGameSource>>>;
