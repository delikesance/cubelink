//! Tâche N14 : tunnel de jeu P2P (TCP local <-> flux QUIC bidirectionnel Iroh).
//!
//! L'hôte expose son monde LAN (`127.0.0.1:<port>`) ; l'invité ouvre un port local éphémère
//! (`127.0.0.1` uniquement) et chaque connexion TCP est relayée dans un flux QUIC bidirectionnel.
//!
//! Sécurité : pair non autorisé = connexion fermée avant toute donnée ; l'hôte ne se connecte qu'à
//! `127.0.0.1:<port du monde>` (jamais une adresse du pair) ; connexions simultanées bornées ;
//! délais de connexion et d'inactivité ; tout est fermé au `stop()`/`drop` (pas de tâche orpheline).
//!
//! L'endpoint de l'hôte doit avoir [`TUNNEL_ALPN`] dans ses ALPN et lui être dédié (il y accepte
//! les connexions entrantes). Le protocole attend que le client TCP parle en premier (Minecraft).

mod guest;
mod host;
mod relay;
#[cfg(test)]
mod tests;

pub use guest::{GuestTunnel, TunnelState};
pub use host::{HostTunnel, TunnelHandler};

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::reach::Reach;

/// Attente du refus éventuel de l'hôte après l'établissement de la connexion.
const SETTLE: Duration = Duration::from_millis(350);

/// Période de revérification de l'autorisation d'une connexion déjà établie (révocation d'accès).
const AUTHZ_RECHECK: Duration = Duration::from_millis(500);

/// ALPN dédié au tunnel de jeu.
pub const TUNNEL_ALPN: &[u8] = b"cubelink/tunnel/1";

/// Décide si un pair (clé publique ed25519) peut ouvrir un tunnel vers le monde de l'hôte.
pub trait TunnelAuthorizer: Send + Sync {
    fn is_allowed(&self, public_key: &[u8; 32]) -> bool;

    /// Appelé une fois la connexion acceptée et le monde servi : `is_allowed` reste un simple test, sans effet de bord.
    fn admitted(&self, _public_key: &[u8; 32]) {}

    /// Raison du refus quand `is_allowed` est faux (annoncée à l'invité, y compris à la révocation) : par défaut « pas ami ».
    fn denial(&self, _public_key: &[u8; 32]) -> Reach {
        Reach::NotFriend
    }
}

/// Autorise un ensemble fixe de clés (tests, usage simple).
#[derive(Debug, Clone, Default)]
pub struct AllowKeys(pub Vec<[u8; 32]>);

impl TunnelAuthorizer for AllowKeys {
    fn is_allowed(&self, public_key: &[u8; 32]) -> bool {
        self.0.contains(public_key)
    }
}

/// Réglages du tunnel.
#[derive(Debug, Clone, Copy)]
pub struct TunnelConfig {
    /// Connexions de jeu simultanées maximales, tous pairs confondus (un groupe Hearth peut dépasser 8 membres).
    pub max_connections: usize,
    /// Connexions simultanées maximales d'un même pair : une partie, un ping de la liste des serveurs et une
    /// reconnexion tiennent dedans, mais un client bogué ou malveillant ne peut pas bloquer les autres.
    pub max_per_peer: usize,
    /// Délai pour établir une connexion (QUIC ou TCP local).
    pub connect_timeout: Duration,
    /// Inactivité maximale d'une connexion relayée (dans un sens).
    pub idle_timeout: Duration,
    /// Durée maximale pendant laquelle l'invité retente de se reconnecter à l'hôte après une coupure.
    pub reconnect_budget: Duration,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            max_connections: 32,
            max_per_peer: 4,
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(120),
            reconnect_budget: Duration::from_secs(10),
        }
    }
}

/// Chemin réseau utilisé (pour l'UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    Direct,
    Relay,
    Unknown,
}

/// Statistiques instantanées.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelStats {
    pub active_connections: usize,
    pub total_connections: u64,
    pub rejected_connections: u64,
    /// Côté invité : flux refusés par l'hôte parce qu'il est plein ou que ce pair a trop de connexions ouvertes
    /// (code [`crate::reach::CLOSE_FULL`]). Toujours 0 côté hôte.
    pub refused_full: u64,
    /// Octets TCP -> QUIC (côté local vers le pair).
    pub bytes_to_peer: u64,
    /// Octets QUIC -> TCP.
    pub bytes_from_peer: u64,
}

#[derive(Default)]
pub(super) struct Counters {
    pub(super) total: AtomicU64,
    pub(super) rejected: AtomicU64,
    pub(super) full: AtomicU64,
    pub(super) up: AtomicU64,
    pub(super) down: AtomicU64,
}

impl Counters {
    pub(super) fn snapshot(&self, sem: &Semaphore, max: usize) -> TunnelStats {
        TunnelStats {
            active_connections: max.saturating_sub(sem.available_permits()),
            total_connections: self.total.load(Ordering::Relaxed),
            rejected_connections: self.rejected.load(Ordering::Relaxed),
            refused_full: self.full.load(Ordering::Relaxed),
            bytes_to_peer: self.up.load(Ordering::Relaxed),
            bytes_from_peer: self.down.load(Ordering::Relaxed),
        }
    }
}
