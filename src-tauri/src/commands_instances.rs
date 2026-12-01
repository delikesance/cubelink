//! Commandes d'instances : liste, création (avec installation), import .mrpack, lancement.

mod agent;
mod create;
mod early_window;
mod launch;
mod launch_events;
mod launcher_import;
mod run_game;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_agent;
mod validate;

use std::sync::Arc;

use core_lib::import_launcher::{DetectedInstance, Launcher};
use core_lib::types::{Instance, LoaderSpec};
use tauri::State;

use crate::state::AppState;

pub use launch_events::state_for;
pub(crate) use validate::valid_id;
pub use validate::{validate_create, validate_mrpack_path};

/// Instances installées.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_list(state: State<'_, Arc<AppState>>) -> Result<Vec<Instance>, String> {
    // Les modpacks reçus d'un ami (instances d'invité) restent hors de la liste : ils ne sont lancés que via « Rejoindre ».
    Ok(state
        .instances_list()
        .into_iter()
        .filter(|i| !core_lib::guest::is_guest_instance(&state.instances, &i.id))
        .collect())
}

/// Crée une instance vide, puis prépare le jeu (progression `import://progress`). Si cette préparation échoue (réseau, Java), l'instance est conservée et `import://deferred` l'annonce : le jeu sera téléchargé au premier lancement.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn instances_create(
    state: State<'_, Arc<AppState>>,
    name: String,
    minecraft: String,
    loader: LoaderSpec,
    ram_mb: u32,
) -> Result<Instance, String> {
    state.instances_create(name, minecraft, loader, ram_mb).await
}

/// Importe un .mrpack, un zip CurseForge ou un zip brut (les champs facultatifs ne servent qu'au zip brut). Avertissements par `import://warning`. La préparation du jeu qui suit l'import est « au mieux » : progression `import://progress` ; si elle échoue, l'instance et ses mods sont conservés et `import://deferred` l'annonce (le jeu sera téléchargé au premier lancement). Seule une erreur d'import elle-même renvoie une erreur. Un `.mrpack` est reconnu auprès de Modrinth par son SHA-1 (meilleur effort, borné à 20 s, silencieux hors ligne) : s'il est connu, `Instance.pack` reçoit son projet et sa version, sinon `pack` reste absent et l'import réussit quand même.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn instances_import_mrpack(
    state: State<'_, Arc<AppState>>,
    path: String,
    name: Option<String>,
    minecraft: Option<String>,
    loader: Option<LoaderSpec>,
    ram_mb: Option<u32>,
) -> Result<Instance, String> {
    state.instances_import_mrpack(&path, name, minecraft, loader, ram_mb).await
}

/// Cherche les instances de Prism / MultiMC, de la Modrinth App et de la CurseForge App (dossiers habituels Windows et Linux, Flatpak compris) ou, avec `path`, dans le dossier choisi (une instance, un dossier d'instances ou la racine d'un lanceur). Lecture seule : rien n'est écrit chez l'autre lanceur. Une instance au loader inconnu de Cubelink est listée avec `unsupported` (raison) et n'est pas importable.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn launcher_import_scan(
    state: State<'_, Arc<AppState>>,
    path: Option<String>,
) -> Result<Vec<DetectedInstance>, String> {
    state.launcher_import_scan(path).await
}

/// Importe l'instance du dossier `path` (relue sur le disque, jamais l'objet reçu d'une recherche) : version de Minecraft et loader repris (version du loader recommandée si le lanceur ne la donne pas), `mods/`, `config/`, `saves/`, `resourcepacks/`, `shaderpacks/`, `options.txt` et `servers.dat` placés dans une nouvelle instance. Les jars et zips de packs vont dans le magasin par hash puis sont liés (lien physique, repli copie), le reste est copié ; la source n'est jamais modifiée ni liée, les liens symboliques ne sont pas suivis. Échec : l'instance n'est pas créée. Progression par `browse://progress`, puis recherche silencieuse de l'illustration par nom (20 s au plus).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn launcher_import_run(
    state: State<'_, Arc<AppState>>,
    path: String,
    launcher: Launcher,
    name: Option<String>,
    ram_mb: Option<u32>,
) -> Result<Instance, String> {
    state.launcher_import_run(&path, launcher, name, ram_mb).await
}

/// Lance l'instance. Progression par `launch://state`, sortie du jeu par `launch://log`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn instances_launch(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.inner().instances_launch(&id).await
}

/// Versions de Minecraft disponibles.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn minecraft_versions(state: State<'_, Arc<AppState>>) -> Result<Vec<String>, String> {
    state.minecraft_versions().await
}
