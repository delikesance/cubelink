//! Adresses des pairs : fusion des IP observées, adresses mémorisées, carnet d'adresses.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use iroh::{EndpointAddr, EndpointId};
use p2p_lib::friends_db::{FriendsDb, PeerAddr};
use p2p_lib::presence::PresenceService;
use p2p_lib::transfer::send::IrohTransport;

use crate::state::lock;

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
pub(super) fn addr_of_ips(id: EndpointId, ips: &[SocketAddr]) -> EndpointAddr {
    ips.iter().fold(EndpointAddr::new(id), |a, ip| a.with_ip_addr(*ip))
}

/// Ligne de base : les IP dans l'ordre de récence (la plus récente en tête), jamais de relais.
pub(super) fn to_peer_addr(ips: &[SocketAddr]) -> PeerAddr {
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
pub(super) struct AddrBook {
    pub(super) peers: Arc<Mutex<HashMap<String, EndpointAddr>>>,
    /// IP de chaque pair dans l'ordre de récence (un `EndpointAddr` les range par ordre de tri, pas de récence).
    pub(super) order: Arc<Mutex<HashMap<String, Vec<SocketAddr>>>>,
    /// Faible : le service de présence détient le destinataire d'adresses (pas de cycle).
    pub(super) presence: std::sync::Weak<PresenceService>,
    pub(super) transport: Arc<IrohTransport>,
    pub(super) db: Arc<FriendsDb>,
}

impl AddrBook {
    /// Fusionne, applique et persiste (seulement si l'adresse a changé). Ne journalise aucune adresse.
    pub(super) fn remember(&self, addr: EndpointAddr) {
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
