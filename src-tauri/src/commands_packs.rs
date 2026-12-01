//! Packs de ressources et shaders d'une instance (onglet « Packs & shaders »).
//!
//! La logique est dans `core_lib::packs` ; ici : contrôles d'instance et de jeu en cours, comme pour les mods.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use core_lib::packs::{self, PackEntry, PackKind};
use tauri::State;

use crate::commands_instances::valid_id;
use crate::error::user_msg;
use crate::state::{lock, AppState};

impl AppState {
    /// Dossier de jeu de l'instance (identifiant valide, instance existante).
    fn packs_game_dir(&self, id: &str) -> Result<PathBuf, String> {
        if !valid_id(id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.instances.get(id).map_err(|e| user_msg(&e))?;
        self.instances.game_dir(id).map_err(|e| user_msg(&e))
    }

    /// Modifier les packs pendant que le jeu tourne (ou se prépare) corromprait l'instance.
    fn packs_ensure_not_running(&self, id: &str) -> Result<(), String> {
        if lock(&self.game).as_deref() == Some(id) {
            return Err(
                "le jeu est en cours d'exécution : ferme-le avant de modifier les packs de cette instance".into()
            );
        }
        Ok(())
    }

    pub async fn packs_list(&self, instance_id: &str, kind: &str) -> Result<Vec<PackEntry>, String> {
        let kind = PackKind::parse(kind).map_err(|e| user_msg(&e))?;
        let dir = self.packs_game_dir(instance_id)?;
        packs::list(&dir, kind).map_err(|e| user_msg(&e))
    }

    pub async fn packs_add(&self, instance_id: &str, kind: &str, path: &str) -> Result<PackEntry, String> {
        let kind = PackKind::parse(kind).map_err(|e| user_msg(&e))?;
        let dir = self.packs_game_dir(instance_id)?;
        self.packs_ensure_not_running(instance_id)?;
        let src = Path::new(path);
        if !src.is_absolute() {
            return Err("chemin de fichier invalide".into());
        }
        let src = src.to_path_buf();
        tokio::task::spawn_blocking(move || packs::add(&dir, kind, &src))
            .await
            .map_err(|_| "ajout interrompu".to_string())?
            .map_err(|e| user_msg(&e))
    }

    pub async fn packs_remove(&self, instance_id: &str, kind: &str, file: &str) -> Result<(), String> {
        let kind = PackKind::parse(kind).map_err(|e| user_msg(&e))?;
        let dir = self.packs_game_dir(instance_id)?;
        self.packs_ensure_not_running(instance_id)?;
        packs::remove(&dir, kind, file).map_err(|e| user_msg(&e))
    }
}

/// Packs de ressources (`resourcepack`) ou shaders (`shader`) d'une instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn packs_list(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    kind: String,
) -> Result<Vec<PackEntry>, String> {
    state.packs_list(&instance_id, &kind).await
}

/// Ajoute un pack de ressources ou un shader (.zip, chemin absolu) à l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn packs_add(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    kind: String,
    path: String,
) -> Result<PackEntry, String> {
    state.packs_add(&instance_id, &kind, &path).await
}

/// Retire un pack de ressources ou un shader de l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn packs_remove(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    kind: String,
    file: String,
) -> Result<(), String> {
    state.packs_remove(&instance_id, &kind, &file).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::test_state;
    use core_lib::types::{Loader, LoaderSpec};

    #[tokio::test]
    async fn packs_commands_roundtrip_and_validation() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let spec = LoaderSpec { loader: Loader::Vanilla, version: String::new() };
        let inst = st.instances.create("T", "1.21.1", spec, 2048).unwrap();
        let src = dir.path().join("Mon Pack.zip");
        std::fs::write(&src, b"xyz").unwrap();
        let path = src.to_str().unwrap();

        let e = st.packs_add(&inst.id, "shader", path).await.unwrap();
        assert!(e.custom && e.file == "Mon Pack.zip");
        assert_eq!(st.packs_list(&inst.id, "shader").await.unwrap().len(), 1);
        assert!(st.packs_list(&inst.id, "resourcepack").await.unwrap().is_empty());
        assert!(st.packs_add(&inst.id, "shader", "relatif.zip").await.is_err());
        assert!(st.packs_list(&inst.id, "mod").await.is_err());
        assert!(st.packs_list("../x", "shader").await.is_err());
        assert!(st.packs_remove(&inst.id, "shader", "../x.zip").await.is_err());

        *lock(&st.game) = Some(inst.id.clone());
        assert!(st.packs_remove(&inst.id, "shader", "Mon Pack.zip").await.unwrap_err().contains("jeu"));
        assert!(st.packs_add(&inst.id, "shader", path).await.is_err());
        *lock(&st.game) = None;
        st.packs_remove(&inst.id, "shader", "Mon Pack.zip").await.unwrap();
        assert!(st.packs_list(&inst.id, "shader").await.unwrap().is_empty());
    }
}
