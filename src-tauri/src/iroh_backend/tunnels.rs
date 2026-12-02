//! Tunnels de jeu : ouverture côté invité (ami ou groupe) et fermeture.

use p2p_lib::reach::Reach;
use p2p_lib::tunnel::GuestTunnel;

use super::{net_err, IrohBackend};
use crate::state::lock;

impl IrohBackend {
    /// Invité : tunnel local vers le monde de l'ami (port `local_port` à donner à Minecraft).
    pub async fn join_tunnel(&self, friend_public_key: &str) -> std::result::Result<GuestTunnel, String> {
        let addr = self.addr_for(friend_public_key)?;
        GuestTunnel::connect(self.endpoint.clone(), addr).await.map_err(|e| match e.downcast_ref::<Reach>() {
            Some(r) => r.message().to_string(),
            None => format!("impossible de joindre le monde de l'ami : {}", net_err(e)),
        })
    }

    /// Ferme le tunnel invité ouvert, s'il existe.
    /// Émet `tunnel://state` `closed` s'il y en avait un, pour que l'interface retire son bandeau.
    pub async fn close_guest_tunnel(&self) {
        // Le relais d'état s'arrête d'abord : l'arrêt du tunnel ne doit pas produire un `reconnecting` parasite.
        if let Some(w) = lock(&self.tunnel_watch).take() {
            w.abort();
        }
        let t = self.guest_tunnel.lock().await.take();
        if let Some(t) = t {
            t.stop().await;
            (self.emit)("tunnel://state", serde_json::json!({ "state": "closed" }));
        }
    }
}

impl IrohBackend {
    /// Ouvre le tunnel invité vers `key` ; `check_reach` : sonde d'abord la présence de l'ami (échec rapide et message clair).
    pub(super) async fn open_tunnel_impl(&self, key: String, check_reach: bool) -> std::result::Result<u16, String> {
        self.close_guest_tunnel().await;
        if check_reach {
            self.ensure_reachable(&key).await?;
        }
        let t = self.join_tunnel(&key).await?;
        let port = t.local_port;
        // Événement `tunnel://state` `{state: "ok" | "reconnecting" | "lost", friend_public_key}` à chaque changement de liaison
        // (`closed` est émis par `close_guest_tunnel`).
        let (mut rx, emit) = (t.subscribe(), self.emit.clone());
        let handle = tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let state = *rx.borrow_and_update();
                emit("tunnel://state", serde_json::json!({ "state": state.as_str(), "friend_public_key": key }));
                if state == p2p_lib::tunnel::TunnelState::Lost {
                    break;
                }
            }
        });
        // Deux ouvertures concurrentes : la tâche de l'ancienne ne doit pas continuer d'émettre.
        if let Some(old) = lock(&self.tunnel_watch).replace(handle) {
            old.abort();
        }
        *self.guest_tunnel.lock().await = Some(t);
        Ok(port)
    }
}
