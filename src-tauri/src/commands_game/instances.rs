//! Gestion d'une instance : arrêt, suppression, paramètres, dossier.

use core_lib::launch_run::LaunchPhase;
use core_lib::types::Instance;

use crate::commands_instances::valid_id;
use crate::error::user_msg;
use crate::state::{lock, AppState};

pub(super) fn check_id(id: &str) -> Result<(), String> {
    if valid_id(id) {
        Ok(())
    } else {
        Err("identifiant d'instance invalide".into())
    }
}

impl AppState {
    /// Arrête le jeu de cette instance. L'évènement `launch://state` passe à `exited` via la boucle de lancement.
    pub async fn instances_kill(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        let handle = {
            let h = lock(&self.game_handle);
            match h.as_ref() {
                Some((gid, g)) if gid == id => Some(g.clone()),
                _ => None,
            }
        };
        match handle {
            Some(g) => g.kill().await.map_err(|e| user_msg(&e)),
            // Préparation en cours (téléchargements, Java) : on lève le drapeau ; la tâche de lancement s'arrête et émet `exited`.
            None => {
                let flag = lock(&self.launch_cancel).as_ref().filter(|(gid, _)| gid == id).map(|(_, f)| f.clone());
                let Some(flag) = flag else { return Err("cette instance n'est pas en cours d'exécution".into()) };
                if !flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    self.emit_state(id, LaunchPhase::Preparing, Some("Annulation en cours…".into()));
                }
                // Le jeu a pu être posé entre la lecture de `game_handle` et la levée du drapeau : la boucle de lancement a alors
                // lu le drapeau avant nous. On relit le handle et on arrête le jeu nous-mêmes (un second arrêt est sans effet).
                let started = lock(&self.game_handle).as_ref().filter(|(gid, _)| gid == id).map(|(_, g)| g.clone());
                if let Some(g) = started {
                    let _ = g.kill().await;
                }
                Ok(())
            }
        }
    }

    pub fn instances_delete(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        if lock(&self.game).as_deref() == Some(id) {
            return Err("impossible de supprimer une instance en cours de lancement ou de jeu".into());
        }
        self.instances.delete(id).map_err(|e| user_msg(&e))?;
        // Nettoyage best effort ; les fichiers du magasin partagé restent au GC.
        let _ = std::fs::remove_dir_all(self.paths.logs.join(id));
        let _ = std::fs::remove_dir_all(self.paths.natives.join(id));
        Ok(())
    }

    pub fn instances_update(
        &self,
        id: &str,
        name: Option<String>,
        ram_mb: Option<u32>,
        java_path: Option<String>,
        jvm_args: Option<String>,
        wrapper: Option<String>,
    ) -> Result<Instance, String> {
        check_id(id)?;
        self.instances
            .update(id, name.as_deref(), ram_mb, java_path.as_deref(), jvm_args.as_deref(), wrapper.as_deref())
            .map_err(|e| user_msg(&e))
    }

    pub fn instances_open_folder(&self, id: &str) -> Result<(), String> {
        check_id(id)?;
        self.instances.get(id).map_err(|e| user_msg(&e))?;
        let dir = self.instances.game_dir(id).map_err(|e| user_msg(&e))?;
        std::fs::create_dir_all(&dir).map_err(|_| "impossible de créer le dossier de jeu".to_string())?;
        if crate::test_hooks::hooks().test_mode {
            return Ok(());
        }
        let program = if cfg!(windows) {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(program)
            .arg(&dir)
            .spawn()
            .map(|_| ())
            .map_err(|_| "impossible d'ouvrir le dossier".to_string())
    }
}
