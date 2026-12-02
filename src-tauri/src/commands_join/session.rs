//! Session de jeu invité : tunnel, lancement, pause, reprise et annulation du transfert.

use std::sync::Arc;

use core_lib::types::{TransferPhase, TransferProgress};

use super::failure::progress;
use crate::error::{sanitize, user_msg};
use crate::state::{lock, AppState, JoinSession};

impl AppState {
    /// Invité : ouvre le tunnel vers le monde de l'ami et renvoie le port local à donner à Minecraft
    /// (« Connexion directe » 127.0.0.1:port). Un seul tunnel à la fois : le précédent est fermé.
    pub async fn join_open_tunnel(&self, friend_public_key: &str) -> Result<u16, String> {
        self.check_friend(friend_public_key)?;
        let port = self.backend().join_open_tunnel(friend_public_key.to_string()).await.map_err(|e| sanitize(&e))?;
        crate::test_hooks::set_guest_tunnel_port(port);
        Ok(port)
    }

    pub async fn join_close_tunnel(&self) {
        self.backend().join_close_tunnel().await;
        crate::test_hooks::set_guest_tunnel_port(0);
    }

    /// Invité : « Rejoindre et jouer ». Ouvre le tunnel vers le monde de l'ami puis lance l'instance invitée avec
    /// connexion automatique à `127.0.0.1:<port du tunnel>`. Le tunnel est refermé à la fin du jeu (ou si le lancement échoue).
    pub async fn join_play(self: &Arc<Self>, friend_public_key: &str, instance_id: &str) -> Result<(), String> {
        self.check_friend(friend_public_key)?;
        if !crate::commands_instances::valid_id(instance_id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if lock(&self.game).is_some() {
            return Err("une partie est déjà en cours de préparation ou de jeu".into());
        }
        let port = self.join_open_tunnel(friend_public_key).await?;
        if let Err(e) = self.launch_with(instance_id, Some(("127.0.0.1".to_string(), port))).await {
            self.join_close_tunnel().await;
            return Err(e);
        }
        Ok(())
    }

    pub(super) fn with_session<R>(&self, f: impl FnOnce(&JoinSession) -> R) -> Result<R, String> {
        lock(&self.join).as_ref().map(f).ok_or_else(|| "aucun transfert en cours".to_string())
    }

    pub fn join_pause(&self) -> Result<(), String> {
        let last = self.with_session(|s| {
            s.control.pause();
            lock(&s.last).clone()
        })?;
        let p = TransferProgress {
            phase: TransferPhase::Paused,
            ..last.unwrap_or_else(|| progress(TransferPhase::Paused))
        };
        self.emit_event("transfer://progress", &p);
        Ok(())
    }

    pub fn join_resume(&self) -> Result<(), String> {
        let last = self.with_session(|s| {
            s.control.resume();
            lock(&s.last).clone()
        })?;
        let p = TransferProgress {
            phase: TransferPhase::Receiving,
            ..last.unwrap_or_else(|| progress(TransferPhase::Receiving))
        };
        self.emit_event("transfer://progress", &p);
        Ok(())
    }

    pub fn join_cancel(&self) -> Result<(), String> {
        self.with_session(|s| s.control.cancel())
    }
}
