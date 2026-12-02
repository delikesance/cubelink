//! Mods d'une instance : liste, icône, contrôle, activation, retrait, ajout.

use std::path::{Path, PathBuf};

use core_lib::mod_check::ModCheck;
use core_lib::mods::ModEntry;
use core_lib::types::{Instance, Loader};
use core_lib::{mod_check, mods};

use crate::commands_instances::valid_id;
use crate::error::user_msg;
use crate::state::{lock, AppState};

impl AppState {
    /// L'instance existe ; son dossier de jeu.
    pub(crate) fn instance_game_dir(&self, id: &str) -> Result<(Instance, PathBuf), String> {
        if !valid_id(id) {
            return Err("identifiant d'instance invalide".into());
        }
        let inst = self.instances.get(id).map_err(|e| user_msg(&e))?;
        let dir = self.instances.game_dir(id).map_err(|e| user_msg(&e))?;
        Ok((inst, dir))
    }

    /// Modifier les mods pendant que le jeu tourne (ou se prépare) corromprait l'instance.
    pub(super) fn ensure_not_running(&self, id: &str) -> Result<(), String> {
        if lock(&self.game).as_deref() == Some(id) {
            return Err(
                "le jeu est en cours d'exécution : ferme-le avant de modifier les mods de cette instance".into()
            );
        }
        Ok(())
    }

    pub async fn mods_list(&self, instance_id: &str) -> Result<Vec<ModEntry>, String> {
        let (_, dir) = self.instance_game_dir(instance_id)?;
        mods::list(&dir).map_err(|e| user_msg(&e))
    }

    pub async fn mods_icon(&self, instance_id: &str, file: &str) -> Result<Option<String>, String> {
        let (_, dir) = self.instance_game_dir(instance_id)?;
        let file = file.to_string();
        tokio::task::spawn_blocking(move || mods::icon(&dir, &file))
            .await
            .map_err(|_| "lecture interrompue".to_string())?
            .map_err(|e| user_msg(&e))
    }

    /// Vérification hors ligne de la compatibilité des mods activés de l'instance.
    pub async fn mods_check(&self, instance_id: &str) -> Result<ModCheck, String> {
        let (inst, dir) = self.instance_game_dir(instance_id)?;
        let loader = match inst.loader.loader {
            Loader::Vanilla => "vanilla",
            Loader::NeoForge => "neoforge",
            Loader::Fabric => "fabric",
            Loader::Quilt => "quilt",
            Loader::Forge => "forge",
        };
        let minecraft = inst.minecraft;
        tokio::task::spawn_blocking(move || mod_check::check(&dir, &minecraft, loader))
            .await
            .map_err(|_| "lecture interrompue".to_string())?
            .map_err(|e| user_msg(&e))
    }

    pub async fn mods_toggle(&self, instance_id: &str, file: &str, enabled: bool) -> Result<(), String> {
        let (_, dir) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        mods::toggle(&dir, file, enabled).map_err(|e| user_msg(&e))
    }

    pub async fn mods_remove(&self, instance_id: &str, file: &str) -> Result<(), String> {
        let (_, dir) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        mods::remove(&dir, file).map_err(|e| user_msg(&e))
    }

    pub async fn mods_add(&self, instance_id: &str, path: &str) -> Result<ModEntry, String> {
        let (_, dir) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        let src = Path::new(path);
        if !src.is_absolute() {
            return Err("chemin de fichier invalide".into());
        }
        let src = src.to_path_buf();
        tokio::task::spawn_blocking(move || mods::add(&dir, &src))
            .await
            .map_err(|_| "ajout interrompu".to_string())?
            .map_err(|e| user_msg(&e))
    }
}
