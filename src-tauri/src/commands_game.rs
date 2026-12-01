//! Commandes de gestion d'instance : arrêt du jeu, suppression, paramètres, dossier, logs.

mod instances;
mod logs;
mod stop;
mod switch;

use std::sync::Arc;

use core_lib::types::Instance;
use tauri::State;

use crate::state::AppState;

pub use logs::{tail_file, LogBatcher, LOG_FLUSH_EVERY, MAX_LOG_BYTES};
pub use stop::{GAME_STOP_TIMEOUT, STAGE_CLOSE_TIMEOUT};

/// Instance du jeu en cours (en préparation ou lancé), `None` sinon.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn game_current(state: State<'_, Arc<AppState>>) -> Option<String> {
    state.game_current()
}

/// Ferme le jeu en cours sans rien relancer (dans la zone intégrée : fermeture propre, le monde est enregistré).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn game_close(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.inner().game_close().await
}

/// Ferme le jeu en cours puis lance l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn game_switch(state: State<'_, Arc<AppState>>, instance_id: String) -> Result<(), String> {
    state.inner().game_switch(&instance_id).await
}

/// Ferme le jeu si besoin puis rejoint l'ami (plan, transfert, jeu). Échoue s'il y a des fichiers à accepter.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn game_join_friend(
    state: State<'_, Arc<AppState>>,
    public_key: String,
    instance_id: Option<String>,
) -> Result<(), String> {
    state.inner().game_join_friend(&public_key, instance_id.as_deref()).await
}

/// Arrête le jeu de l'instance. Pendant la préparation (état `preparing`), annule le lancement : `launch://state` passe à `exited` sans message.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn instances_kill(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.instances_kill(&id).await
}

/// Supprime l'instance (refusé si elle est en lancement ou en jeu).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_delete(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.instances_delete(&id)?;
    // Les jars de l'instance restent dans le cache tant qu'une autre instance les utilise : le balayage libère le reste.
    state.inner().store_gc_later(std::time::Duration::from_secs(2), crate::state::STORE_GC_DELETE_MIN_AGE);
    Ok(())
}

/// Modifie les champs donnés d'une instance (les autres restent). `wrapper` : commande d'enrobage placée devant Java, Linux seulement ; chaîne vide = aucune. `java_path` : `""` efface le chemin Java de l'instance, `null` le laisse inchangé ; un Java dont la version ne convient pas à Minecraft fait échouer le lancement (le Java global, lui, est alors ignoré). `jvm_args` et `wrapper` sont découpés façon shell (guillemets simples ou doubles pour une valeur avec espaces) ; un guillemet non fermé est refusé.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_update(
    state: State<'_, Arc<AppState>>,
    id: String,
    name: Option<String>,
    ram_mb: Option<u32>,
    java_path: Option<String>,
    jvm_args: Option<String>,
    wrapper: Option<String>,
) -> Result<Instance, String> {
    state.instances_update(&id, name, ram_mb, java_path, jvm_args, wrapper)
}

/// Ouvre le dossier de l'instance dans le gestionnaire de fichiers.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_open_folder(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.instances_open_folder(&id)
}

/// Fin de `latest.log` (ou `latest.log.old`) de l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn instances_logs(state: State<'_, Arc<AppState>>, id: String) -> Result<String, String> {
    state.instances_logs(&id)
}

#[cfg(test)]
mod tests;
