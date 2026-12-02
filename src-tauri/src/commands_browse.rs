//! « Parcourir » (recherche / installation CurseForge et Modrinth) et gestion des mods d'une instance.
//!
//! La logique est dans `core_lib::browse` et `core_lib::mods` ; ici : état de l'application, événements
//! `browse://progress`, création d'instance pour les modpacks et surcharges de test.

mod mod_fix;
mod mod_list;
mod pack_update;
mod providers;
mod search;

use std::sync::Arc;

use core_lib::browse::{BrowseInstallInput, BrowsePage, BrowseQuery, BrowseVersion};
use core_lib::mod_check::ModCheck;
use core_lib::mod_fix::{ContentCheck, FixPlan, FixResult};
use core_lib::modpack_update::{ModpackUpdate, ModpackUpdateResult};
use core_lib::mods::ModEntry;
use core_lib::types::Instance;
use tauri::State;

use crate::state::AppState;

pub(crate) use pack_update::pack_update_running;
pub(crate) use providers::providers;
pub use providers::{cf_resolver, TEST_CF_KEY};
pub use search::BrowseInstallResult;

/// Recherche dans le catalogue (Modrinth ou CurseForge). Pour une instance Quilt, la recherche de mods inclut aussi les mods Fabric (OU de facettes sur Modrinth, pas de `modLoaderType` sur CurseForge).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn browse_search(state: State<'_, Arc<AppState>>, query: BrowseQuery) -> Result<BrowsePage, String> {
    state.browse_search(query).await
}

/// Versions d'un projet du catalogue, filtrées par version de Minecraft et loader.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn browse_versions(
    state: State<'_, Arc<AppState>>,
    source: String,
    id: String,
    kind: String,
    minecraft: Option<String>,
    loader: Option<String>,
) -> Result<Vec<BrowseVersion>, String> {
    state.browse_versions(&source, &id, &kind, minecraft.as_deref(), loader.as_deref()).await
}

/// Installe un projet du catalogue (nouvelle instance pour un modpack). Un mod remplace les jars du même mod déjà présents sous un autre nom (modpack, ajout manuel) : ils vont dans `mods/.cubelink-backup/<id>/` (restaurables avec `mods_fix_undo` sur cet id ; le résultat de `browse_install` ne le renvoie pas encore, donc l'interface n'offre pas d'annulation). Une dépendance déjà fournie par un jar activé sous un autre nom est ignorée. Un pack de ressources ou un shader remplace les anciennes versions du même projet (sans sauvegarde : il se retélécharge) ; sa provenance est consignée dans `.cubelink-mods.json` sous la clé `dossier/fichier` (`shaderpacks/x.zip`), les mods gardent leur clé nue. Un pack posé avant ce correctif n'a pas de provenance. Pour un modpack, l'origine installée (`Instance.pack` : `source`, `project_id`, `version_id` de la version réellement téléchargée ; pour CurseForge, l'id du fichier) est enregistrée dans `instance.json` avant la récupération de l'illustration. Progression par `browse://progress`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn browse_install(
    state: State<'_, Arc<AppState>>,
    input: BrowseInstallInput,
) -> Result<BrowseInstallResult, String> {
    state.browse_install(input).await
}

/// Mods d'une instance (activés ou non).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_list(state: State<'_, Arc<AppState>>, instance_id: String) -> Result<Vec<ModEntry>, String> {
    state.mods_list(&instance_id).await
}

/// Icône d'un mod lue dans son jar (data URL 64 px), `None` s'il n'en a pas.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_icon(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    file: String,
) -> Result<Option<String>, String> {
    state.mods_icon(&instance_id, &file).await
}

/// Vérifie la compatibilité des mods installés (dépendances, incompatibilités, version, loader, doublons).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_check(state: State<'_, Arc<AppState>>, instance_id: String) -> Result<ModCheck, String> {
    state.mods_check(&instance_id).await
}

/// Mod : compatibilité avec une instance (déjà installé, version recommandée, verdicts, blocages). Pack de ressources et shader : seulement `installed` (fichiers du projet encore présents dans `resourcepacks/` ou `shaderpacks/`, d'après la provenance ; pas de verdicts). Modpack : résultat vide.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn browse_check(
    state: State<'_, Arc<AppState>>,
    source: String,
    id: String,
    kind: String,
    instance_id: String,
    version_id: Option<String>,
) -> Result<ContentCheck, String> {
    state.browse_check(&source, &id, &kind, &instance_id, version_id.as_deref()).await
}

/// Calcule les corrections possibles des problèmes de mods, sans rien modifier.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_fix_plan(state: State<'_, Arc<AppState>>, instance_id: String) -> Result<FixPlan, String> {
    state.mods_fix_plan(&instance_id).await
}

/// Applique les actions choisies du plan ; les fichiers remplacés sont sauvegardés (annulable). Progression par `mods-fix://progress`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_fix_apply(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    plan_id: String,
    action_ids: Vec<String>,
) -> Result<FixResult, String> {
    state.mods_fix_apply(&instance_id, &plan_id, action_ids).await
}

/// Annule une correction à partir de sa sauvegarde.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_fix_undo(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    backup_id: String,
) -> Result<ModCheck, String> {
    state.mods_fix_undo(&instance_id, &backup_id).await
}

/// Mise à jour disponible pour le modpack installé depuis Modrinth ou CurseForge (`None` : à jour, instance sans origine de modpack, ou CurseForge sans clé d'API). Seules les versions compatibles avec l'instance (même Minecraft, même loader) sont proposées, jamais une plus ancienne, ni un pack serveur CurseForge, et une pré-version seulement si la version installée en est une. Résultat gardé 30 minutes ; en cas d'erreur réseau la commande échoue et l'interface l'ignore.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn modpack_update_check(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
) -> Result<Option<ModpackUpdate>, String> {
    state.modpack_update_check(&instance_id).await
}

/// Met le modpack d'une instance à la version `version_id` (Modrinth ou CurseForge, même Minecraft et même loader ; sinon refus). Compare l'ancien pack (relevé de l'instance, sinon retéléchargé par `Instance.pack.version_id`), le nouveau et le disque : un fichier du pack n'est remplacé ou retiré que s'il est encore identique à l'ancien ; un fichier modifié par le joueur est gardé (liste `kept`) ; un fichier « tolérant » du nouveau pack introuvable (mod CurseForge non redistribuable) n'arrête pas la mise à jour : il n'est ni ajouté ni remplacé et figure dans `missing`, à poser par le joueur ; ceux qu'il a ajoutés, `saves/`, `options.txt`, `servers.dat` et `logs/` ne sont jamais touchés. Tout est téléchargé avant la première modification ; l'ancien état va dans `<instance>/minecraft/.cubelink-pack-backup/<backup_id>/` (3 sauvegardes gardées) et `Instance.pack` (et la version du loader) change en dernier. Relevé : `<instance>/minecraft/.cubelink-pack-record.json` (empreintes attendues du pack, écrit à l'installation et daté par l'origine, réécrit après une mise à jour, restauré par l'annulation ; ignoré s'il est illisible, contient un chemin invalide ou ne correspond plus à `Instance.pack`). CurseForge sans relevé : ancien pack et empreintes de l'API (refus sans clé) ; refus avant tout téléchargement si un jar de l'ancien pack d'empreinte inconnue est sur le disque et que la nouvelle version le retire ou le change (il resterait en double). Refusé si le jeu tourne ou si une autre mise à jour de l'instance est en cours. Progression par `browse://progress`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn modpack_update_apply(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    version_id: String,
) -> Result<ModpackUpdateResult, String> {
    state.modpack_update_apply(&instance_id, &version_id).await
}

/// Annule une mise à jour de modpack à partir de sa sauvegarde : retire les fichiers ajoutés, remet ceux qui avaient été déplacés, l'ancienne origine du pack et l'ancien loader. Un fichier que le joueur a modifié depuis la mise à jour reste tel quel. Refusé si une mise à jour plus récente a eu lieu depuis, si le jeu tourne ou si une autre opération est en cours.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn modpack_update_undo(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    backup_id: String,
) -> Result<Instance, String> {
    state.modpack_update_undo(&instance_id, &backup_id).await
}

/// Active ou désactive un mod (`.disabled`).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_toggle(
    state: State<'_, Arc<AppState>>,
    instance_id: String,
    file: String,
    enabled: bool,
) -> Result<(), String> {
    state.mods_toggle(&instance_id, &file, enabled).await
}

/// Supprime un mod de l'instance.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_remove(state: State<'_, Arc<AppState>>, instance_id: String, file: String) -> Result<(), String> {
    state.mods_remove(&instance_id, &file).await
}

/// Ajoute un jar à l'instance (chemin absolu).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn mods_add(state: State<'_, Arc<AppState>>, instance_id: String, path: String) -> Result<ModEntry, String> {
    state.mods_add(&instance_id, &path).await
}

#[cfg(test)]
mod tests;
