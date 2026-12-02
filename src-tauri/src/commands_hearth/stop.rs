//! Arrêt des serveurs de groupe : un groupe, tous, et fin de partie commune.

use std::sync::Arc;
use std::time::Duration;

use p2p_lib::hearth::model::GroupId;

use super::{gid, SHUTDOWN_BUDGET};
use crate::hearth::StopMode;
use crate::state::AppState;

impl AppState {
    /// Arrête le serveur du groupe : publie la version, relâche le bail (les joueurs encore là reçoivent la passation).
    pub async fn hearth_stop(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let g = gid(id)?;
        let rt = self.hearth.clone();
        let host = rt.active(&g).ok_or("ce serveur n'est pas lancé sur ce PC")?;
        if self.game_current().as_deref() == Some(host.instance_id.as_str()) {
            self.game_close().await?;
            let _ = self.stop_game_and_wait(Duration::from_secs(30)).await;
        }
        self.hearth_stop_inner(g).await;
        Ok(())
    }

    /// Arrête tous les serveurs de groupe de ce PC (fermeture de Cubelink) : publication, bail relâché, partage fermé. Le
    /// second appelant attend la fin du premier.
    pub async fn hearth_stop_all(self: &Arc<Self>) {
        self.hearth_stop_all_with(StopMode::Normal).await;
    }

    /// [`Self::hearth_stop_all`] avec le mode d'arrêt. En [`StopMode::Shutdown`] (la machine s'éteint), tous les groupes sont
    /// arrêtés ensemble sous un budget global court ([`SHUTDOWN_BUDGET`]) au lieu de 150 s chacun.
    pub async fn hearth_stop_all_with(self: &Arc<Self>, mode: StopMode) {
        let _one_at_a_time = self.hearth.stop_all_guard().await;
        match mode {
            StopMode::Normal => {
                for g in self.hearth.active_groups() {
                    if tokio::time::timeout(Duration::from_secs(150), self.hearth_stop_inner(g)).await.is_err() {
                        tracing::warn!("l'arrêt du serveur du groupe {g} a pris trop de temps à la fermeture");
                    }
                }
            }
            StopMode::Shutdown => {
                let mut stops = tokio::task::JoinSet::new();
                for g in self.hearth.active_groups() {
                    let st = self.clone();
                    stops.spawn(async move { st.hearth_stop_inner_with(g, StopMode::Shutdown).await });
                }
                let all = async { while stops.join_next().await.is_some() {} };
                if tokio::time::timeout(SHUTDOWN_BUDGET, all).await.is_err() {
                    tracing::warn!(
                        "l'arrêt des serveurs de groupe a dépassé {} s : la machine s'éteint",
                        SHUTDOWN_BUDGET.as_secs()
                    );
                }
            }
        }
    }

    /// Arrête le serveur du groupe `g` et ferme tout ce qui s'y rattache (partage, accès, état de lancement). Appelé aussi
    /// quand le serveur s'arrête tout seul.
    pub(crate) async fn hearth_stop_inner(self: &Arc<Self>, g: GroupId) {
        self.hearth_stop_inner_with(g, StopMode::Normal).await;
    }

    pub(crate) async fn hearth_stop_inner_with(self: &Arc<Self>, g: GroupId, mode: StopMode) {
        // Groupe oublié pendant la partie : le serveur est déjà arrêté, il ne reste que le partage et l'état à fermer.
        if self.hearth.active(&g).is_some() {
            match self.hearth.finish_hosting_with(g, mode).await {
                Ok(_) => {}
                Err(e) => tracing::warn!("arrêt du serveur du groupe {g} : {e}"),
            }
        }
        self.backend().host_stop_sharing();
        self.access.close_group(&g);
        self.hearth.set_play(&g, None);
    }
}
