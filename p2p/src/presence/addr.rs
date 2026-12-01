//! Adresse observée d'un pair connecté et réception de ses adresses.

use std::sync::{Arc, Mutex};

use iroh::endpoint::Connection;
use iroh::{EndpointAddr, TransportAddr};

/// Reçoit l'adresse observée d'un ami (relais + IP des chemins de la connexion) après une sonde réussie
/// ou une connexion entrante d'un ami. Appelé de façon synchrone : ne doit pas bloquer.
pub type AddrSink = Arc<dyn Fn(EndpointAddr) + Send + Sync>;

pub(super) type SharedSink = Arc<Mutex<Option<AddrSink>>>;

pub(super) fn notify(slot: &SharedSink, addr: EndpointAddr) {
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
