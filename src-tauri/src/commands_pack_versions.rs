//! Commande `modpack_versions` : versions du modpack d'une instance, pour en changer depuis sa page (menu déroulant).
//! Le changement lui-même passe par `modpack_update_apply` (plus récente ou plus ancienne, annulable).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use core_lib::modpack_update::{self, ModpackVersion};
use tauri::State;

use crate::commands_browse::providers;
use crate::error::user_msg;
use crate::state::{lock, AppState};

/// Durée de vie de la liste en cache (comme la détection de mise à jour).
const VERSIONS_TTL: Duration = Duration::from_secs(30 * 60);

/// Par instance : version installée au moment de la requête, date, liste. Une autre version installée invalide l'entrée.
type VersionsCache = Mutex<HashMap<String, (String, Instant, Vec<ModpackVersion>)>>;

fn versions_cache() -> &'static VersionsCache {
    static CACHE: OnceLock<VersionsCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

impl AppState {
    /// Versions du modpack de l'instance (voir [`modpack_update::versions`]), gardées 30 minutes par version installée.
    pub async fn modpack_versions(&self, instance_id: &str) -> Result<Vec<ModpackVersion>, String> {
        let (inst, _) = self.instance_game_dir(instance_id)?;
        let Some(installed) = inst.pack.as_ref().map(|p| p.version_id.clone()) else {
            return Ok(vec![]);
        };
        if let Some((v, at, list)) = lock(versions_cache()).get(instance_id) {
            if *v == installed && at.elapsed() < VERSIONS_TTL {
                return Ok(list.clone());
            }
        }
        let list = modpack_update::versions(&providers(), &inst).await.map_err(|e| user_msg(&e))?;
        lock(versions_cache()).insert(instance_id.to_string(), (installed, Instant::now(), list.clone()));
        Ok(list)
    }
}

/// Versions du modpack installé depuis Modrinth ou CurseForge, compatibles avec l'instance (même Minecraft, même loader), de la plus récente à la plus ancienne, pré-versions comprises ; la version installée porte `installed`. Vide : instance sans origine de modpack ou CurseForge sans clé d'API. Résultat gardé 30 minutes tant que la version installée ne change pas ; en cas d'erreur réseau la commande échoue. Changer de version : `modpack_update_apply`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn modpack_versions(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
) -> Result<Vec<ModpackVersion>, String> {
    state.modpack_versions(&instance_id).await
}

#[cfg(test)]
mod tests {
    use crate::state::test_support::test_state;
    use core_lib::types::{Loader, LoaderSpec, PackOrigin};

    #[tokio::test]
    async fn refuses_an_invalid_id_and_is_empty_without_a_known_modpack() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let inst = st
            .instances
            .create("T", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
            .unwrap();

        assert!(st.modpack_versions("../x").await.unwrap_err().contains("invalide"));
        assert!(st.modpack_versions(&inst.id).await.unwrap().is_empty());
        st.instances
            .set_pack(
                &inst.id,
                Some(PackOrigin { source: "autre".into(), project_id: "P".into(), version_id: "v1".into() }),
            )
            .unwrap();
        assert!(st.modpack_versions(&inst.id).await.unwrap().is_empty());
    }
}
