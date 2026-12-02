//! Adresses des pairs côté backend : sa propre adresse, ajout d'un pair, joignabilité.

use iroh::{EndpointAddr, EndpointId};
use p2p_lib::presence::ping_reach;
use p2p_lib::reach::Reach;

use super::{IrohBackend, REACH_TIMEOUT};
use crate::state::lock;

impl IrohBackend {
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

    pub(super) fn addr_for(&self, key: &str) -> std::result::Result<EndpointAddr, String> {
        if let Some(a) = lock(&self.peers).get(key) {
            return Ok(a.clone());
        }
        let bytes: [u8; 32] = hex::decode(key).ok().and_then(|b| b.try_into().ok()).ok_or("clé publique invalide")?;
        let id = EndpointId::from_bytes(&bytes).map_err(|_| "clé publique invalide".to_string())?;
        Ok(EndpointAddr::new(id))
    }
}
