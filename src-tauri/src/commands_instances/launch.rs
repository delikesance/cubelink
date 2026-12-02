//! Lancement d'une instance : vérifications synchrones, zone intégrée, tâche de fond.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::launch_run::{LaunchPhase, LaunchStateEvent};
use core_lib::types::{Instance, Profile};

use super::early_window::set_early_window;
use super::launch_events::GameGuard;
use super::validate::valid_id;
use crate::error::user_msg;
use crate::state::{lock, AppState};

impl AppState {
    /// Mémoire donnée au jeu (Mo) : réglage de l'instance, sinon réglage global, sinon « Automatique ». Les mods sont
    /// comptés sur le disque à l'instant du lancement : ceux d'un monde d'ami viennent d'être synchronisés.
    pub(crate) fn launch_ram_mb(&self, inst: &Instance) -> u32 {
        let mods = self.instances.mod_count(&inst.id).unwrap_or(inst.mod_count);
        core_lib::instance::effective_ram_mb(
            inst.ram_mb,
            self.settings_get().default_ram_mb,
            mods,
            core_lib::sysmem::physical_ram_mb(),
        )
    }

    /// Vérifications synchrones puis tâche de fond ; la progression passe par `launch://state`.
    pub async fn instances_launch(self: &Arc<Self>, id: &str) -> Result<(), String> {
        // Un jeu tourne dans la zone integree : lancer une autre instance = changement de modpack (fermeture propre puis lancement).
        // Un jeu dans sa propre fenetre (reglage coupe, repli) garde le comportement habituel : refus, une partie est en cours.
        if self.stage.staged() && lock(&self.game_handle).as_ref().is_some_and(|(g, _)| g != id) {
            return self.game_switch(id).await;
        }
        self.launch_with(id, None).await
    }

    /// Lance l'instance ; `join` : (hôte, port) à rejoindre automatiquement (tunnel invité, refermé à la fin du jeu).
    pub(crate) async fn launch_with(self: &Arc<Self>, id: &str, join: Option<(String, u16)>) -> Result<(), String> {
        let r = self.launch_checked(id, join).await;
        if let Err(e) = &r {
            // Apres un changement de modpack le rideau attend ce lancement, ferme a mi-barre : s'il est refuse, le rideau se
            // rouvre sur le launcher, ou l'interface affiche l'erreur rendue ici.
            self.stage.abort_switch(&format!("lancement refuse : {e}"));
        }
        r
    }

    pub(super) async fn launch_checked(self: &Arc<Self>, id: &str, join: Option<(String, u16)>) -> Result<(), String> {
        if self.quit.quitting() {
            return Err("Cubelink est en train de se fermer".into());
        }
        if !valid_id(id) {
            return Err("identifiant d'instance invalide".into());
        }
        if crate::commands_browse::pack_update_running(id) {
            return Err("une mise à jour du modpack est en cours : attends qu'elle se termine avant de jouer".into());
        }
        let inst = self.instances.get(id).map_err(|e| user_msg(&e))?;
        let profile = self.auth_status_refresh().await.ok_or("connectez-vous avant de lancer le jeu")?;
        let token = match &profile {
            Profile::Online { .. } => Some(self.online_token().await?),
            Profile::Offline { .. } => None,
        };
        {
            let mut g = lock(&self.game);
            if g.is_some() {
                return Err("une partie est déjà en cours de préparation ou de jeu".into());
            }
            *g = Some(inst.id.clone());
            // Sous le verrou `game` : un seul lancement à la fois, donc un seul drapeau.
            *lock(&self.launch_cancel) = Some((inst.id.clone(), Arc::new(AtomicBool::new(false))));
        }
        // Zone de jeu integree : les panneaux se ferment des le clic (sur le launcher, ou sur le jeu qui vient de se fermer).
        let what = format!("{} ({}, {:?})", inst.id, inst.minecraft, inst.loader.loader);
        if let Some(why) = self.stage.unavailable_reason() {
            self.stage.note(&format!("lancement de {what} hors de la fenetre du launcher : {why}"));
        } else {
            self.stage.note(&format!("lancement de {what} dans la fenetre du launcher"));
            if let Ok(dir) = self.instances.game_dir(&inst.id) {
                // NeoForge (FML 4) : l'ecran precoce cree la fenetre cachee, la fait repondre toutes les 50 ms pendant le
                // chargement des mods puis la rend au jeu (meme fenetre). Le couper (`false`) gele la fenetre ~20 s : on le garde.
                // Forge : non verifie, on garde l'ancien choix (ecran precoce coupe).
                let early = match inst.loader.loader {
                    core_lib::types::Loader::NeoForge => Some(true),
                    core_lib::types::Loader::Forge => Some(false),
                    _ => None,
                };
                if let Some(on) = early {
                    if let Err(e) = set_early_window(&dir.join("config").join("fml.toml"), on) {
                        tracing::warn!("fml.toml : {e}");
                    }
                }
                self.stage.begin(
                    &inst.name,
                    &dir.join("mods"),
                    &self.paths.logs.join(&inst.id).join("launch-profile.json"),
                );
            }
        }
        // Ce lancement n'est pas entre dans la zone integree (reglage coupe, session coupee, dossier illisible) : un rideau
        // laisse ferme par un changement de modpack n'aurait plus personne pour le rouvrir.
        if !self.stage.staged() {
            self.stage.abort_switch("le jeu suivant s'ouvre hors de la fenetre du launcher");
        }
        let me = self.clone();
        let cancel = lock(&self.launch_cancel).as_ref().map(|(_, f)| f.clone()).unwrap_or_default();
        // Runtime de Tauri (et non `tokio::spawn`) : valable même appelée hors d'un runtime tokio.
        tauri::async_runtime::spawn(async move {
            let id = inst.id.clone();
            let cancelled = {
                let _guard = GameGuard(me.clone());
                let joined = join.is_some();
                let cancelled = me.run_game(inst, profile, token, join, cancel).await;
                me.stage.run_finished();
                if joined {
                    me.join_close_tunnel().await;
                }
                cancelled
            };
            // Annulé pendant la préparation : `exited` part une fois `game` libéré, pour qu'un nouveau clic sur « Jouer » passe.
            // Le verrou `game` reste tenu pendant l'émission : un lancement concurrent de la même instance (ami, lien profond)
            // ne peut pas poser son `preparing` avant, donc cet `exited` ne périme jamais le suivant.
            if cancelled {
                let game = lock(&me.game);
                if game.is_none() {
                    me.emit_state(&id, LaunchPhase::Exited, None);
                }
            }
        });
        Ok(())
    }

    pub(crate) fn emit_state(&self, id: &str, state: LaunchPhase, message: Option<String>) {
        self.emit_event("launch://state", &LaunchStateEvent { id: id.to_string(), state, message });
    }
}
