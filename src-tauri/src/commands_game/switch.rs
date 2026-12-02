//! Changement de jeu et rejoindre un ami.

use std::sync::Arc;
use std::time::Duration;

use super::instances::check_id;
use crate::error::user_msg;
use crate::state::{lock, AppState};

/// Délai maximal du téléchargement du monde d'un ami avant d'abandonner l'attente.
pub(super) const JOIN_WAIT_TIMEOUT: Duration = Duration::from_secs(2 * 3600);

impl AppState {
    /// Change de modpack : ferme le jeu en cours (la confirmation est à la charge de l'interface), attend sa fin,
    /// puis lance `instance_id`. Les vérifications (instance, compte) passent AVANT la fermeture du jeu.
    pub async fn game_switch(self: &Arc<Self>, instance_id: &str) -> Result<(), String> {
        check_id(instance_id)?;
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if self.auth_status_refresh().await.is_none() {
            return Err("connectez-vous avant de lancer le jeu".into());
        }
        let title = self.instances.get(instance_id).map(|i| i.name).unwrap_or_default();
        self.close_game_for_switch(&title).await?;
        self.launch_with(instance_id, None).await
    }

    /// Rejoint le monde d'un ami depuis n'importe où (p. ex. le panneau en jeu). Enchaîne `join_plan` (échec
    /// rapide : ami hors ligne ou rien d'ouvert, le jeu en cours n'est alors pas touché), `join_start` (sauf si
    /// `instance_id`, une instance invitée déjà créée, est fournie), fermeture du jeu en cours, puis `join_play`.
    /// Le jeu actuel reste ouvert pendant le téléchargement ; la progression passe par `transfer://progress`.
    pub async fn game_join_friend(self: &Arc<Self>, public_key: &str, instance_id: Option<&str>) -> Result<(), String> {
        self.check_friend(public_key)?;
        if let Some(id) = instance_id {
            check_id(id)?;
            self.instances.get(id).map_err(|e| user_msg(&e))?;
        }
        if self.auth_status_refresh().await.is_none() {
            return Err("connectez-vous avant de lancer le jeu".into());
        }
        let plan = self.join_plan(public_key).await?;
        let instance = match instance_id {
            Some(id) => id.to_string(),
            None => {
                // Pas de case de confiance ici : des fichiers inconnus ou non vérifiés font échouer le départ, et
                // l'utilisateur les accepte depuis l'écran « Rejoindre ». Sauf les jars d'un ami « Installer ses mods
                // sans me demander » (`join_plan` les dispense d'accord) ; ses scripts KubeJS font encore échouer le départ.
                self.join_start(public_key, None, &plan.manifest_hash, false).await?;
                let deadline = tokio::time::Instant::now() + JOIN_WAIT_TIMEOUT;
                while lock(&self.join).is_some() {
                    if tokio::time::Instant::now() >= deadline {
                        return Err("le téléchargement du monde de l'ami est trop long".into());
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                lock(&self.last_join_instance).clone().ok_or("la préparation du monde de l'ami a échoué")?
            }
        };
        let title = self.instances.get(&instance).map(|i| i.name).unwrap_or_default();
        self.close_game_for_switch(&title).await?;
        let r = self.join_play(public_key, &instance).await;
        if let Err(e) = &r {
            // `join_play` peut echouer avant meme d'atteindre le lancement (tunnel vers l'ami) : le rideau ferme par le
            // changement de modpack se rouvre sur le launcher, qui affiche l'erreur.
            self.stage.abort_switch(&format!("impossible de rejoindre l'ami : {e}"));
        }
        r
    }

    /// Instance du jeu en cours (en préparation ou lancé), sinon `None`.
    pub fn game_current(&self) -> Option<String> {
        lock(&self.game).clone()
    }

    /// Ferme le jeu en cours sans rien relancer (bouton « Fermer » du panneau en jeu). Dans la zone intégrée, le jeu reçoit
    /// une demande de fermeture et enregistre son monde, jamais forcé ; la fin du jeu ramène le launcher par le rideau.
    /// Hors de la zone : arrêt propre puis forcé après le délai habituel. Rend la main sans attendre la fin du jeu.
    pub async fn game_close(&self) -> Result<(), String> {
        let Some(id) = self.game_current() else { return Ok(()) };
        if self.stage.staged() && lock(&self.game_handle).is_some() {
            if self.kill_loading_game("fermeture depuis le panneau pendant le chargement").await {
                return Ok(());
            }
            self.stage.request_close();
            return Ok(());
        }
        self.instances_kill(&id).await
    }
}
