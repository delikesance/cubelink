//! Commandes `hearth_*` : serveurs de groupe (docs/hearth.md § 7 à 9, docs/contrats.md).
//!
//! Le runtime (`hearth.rs`) tient les groupes, les baux et les versions ; ici on enchaîne ce qui touche le reste de
//! l'application : instances, compte, lancement du jeu, partage du tunnel.
mod group;
mod host;
mod queries;
mod stop;

use std::sync::Arc;
use std::time::Duration;

use core_lib::types::{HearthCard, HearthDetail, HearthExport, HearthInvite, HearthWorld};
use p2p_lib::hearth::model::GroupId;
use p2p_lib::presence::PeerKey;
use serde::Serialize;
use tauri::State;

use crate::hearth::{parse_key, HearthRuntime, LeaveError};
use crate::state::AppState;

/// Longueur maximale du nom d'un groupe (caractères).
const MAX_NAME: usize = 64;
/// Budget global de l'arrêt des serveurs de groupe quand la machine s'éteint (tous les groupes ensemble).
pub const SHUTDOWN_BUDGET: Duration = Duration::from_secs(25);

/// Réponse de `hearth_eula`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
pub struct HearthEula {
    pub accepted: bool,
    pub url: String,
}

pub(crate) fn gid(id: &str) -> Result<GroupId, String> {
    HearthRuntime::parse_id(id)
}

pub(crate) fn key(k: &str) -> Result<PeerKey, String> {
    parse_key(k).ok_or_else(|| "clé publique invalide".to_string())
}

// ---------------------------------------------------------------------------------------------------------
// Commandes Tauri
// ---------------------------------------------------------------------------------------------------------

type S<'a> = State<'a, Arc<AppState>>;

/// Serveurs de groupe de ce PC (cartes de l'accueil).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_list(state: S<'_>) -> Vec<HearthCard> {
    state.hearth_list()
}

/// Page d'un serveur de groupe : membres, versions du monde, votes, réglages.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_detail(state: S<'_>, id: String) -> Result<HearthDetail, String> {
    state.hearth_detail(&id).await
}

/// Mondes d'une instance, proposés à la création d'un groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_worlds(state: S<'_>, instance_id: String) -> Result<Vec<HearthWorld>, String> {
    state.hearth_worlds(&instance_id).await
}

/// Crée un serveur de groupe à partir d'une instance (et d'un de ses mondes) et invite les amis donnés.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_create(
    state: S<'_>,
    name: String,
    instance_id: String,
    world: Option<String>,
    members: Vec<String>,
) -> Result<HearthCard, String> {
    state.inner().hearth_create(&name, &instance_id, world, members).await
}

/// Invitations à des groupes reçues d'amis.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_invites(state: S<'_>) -> Vec<HearthInvite> {
    state.hearth_invites()
}

/// Accepte une invitation à un groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_invite_accept(state: S<'_>, id: String) -> Result<(), String> {
    state.hearth_invite_accept(&id)
}

/// Écarte une invitation à un groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_invite_dismiss(state: S<'_>, id: String) -> Result<(), String> {
    state.hearth_invite_dismiss(&id)
}

/// Joue sur le serveur du groupe : le rejoint s'il est hébergé, sinon l'héberge sur ce PC.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_play(state: S<'_>, id: String) -> Result<(), String> {
    state.inner().hearth_play(&id).await
}

/// Confirme l'hébergement sans la majorité du groupe, après une erreur `confirm_host|…` de la commande qui démarre le serveur.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_confirm_host(state: S<'_>, id: String) -> Result<(), String> {
    state.hearth_confirm_host(&id)
}

/// Arrête le serveur du groupe hébergé sur ce PC (monde publié, bail relâché).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_stop(state: S<'_>, id: String) -> Result<(), String> {
    state.inner().hearth_stop(&id).await
}

/// Jouer depuis la dernière version complète quand le contenu de la dernière version n'est chez personne de joignable.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_play_from_previous(state: S<'_>, id: String) -> Result<(), String> {
    state.inner().hearth_play_from_previous(&id).await
}

/// Jouer depuis une version complète choisie dans l'historique (branche : fourche à résoudre).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_play_from_version(state: S<'_>, id: String, version_id: String) -> Result<(), String> {
    state.inner().hearth_play_from_version(&id, &version_id).await
}

/// Exporter une version du monde du groupe en monde solo, dans les mondes de l'instance liée.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_export_solo(state: S<'_>, id: String, version_id: Option<String>) -> Result<HearthExport, String> {
    state.inner().hearth_export_solo(&id, version_id.as_deref()).await
}

/// Choix du groupe après une partie mal terminée.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_unclean_choice(state: S<'_>, id: String, choice: String) -> Result<(), String> {
    state.inner().hearth_unclean_choice(&id, &choice).await
}

/// Associe l'instance locale du modpack au groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_set_instance(state: S<'_>, id: String, instance_id: String) -> Result<(), String> {
    state.hearth_set_instance(&id, &instance_id).await
}

/// Propose d'ajouter un ami au groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_add_member(state: S<'_>, id: String, public_key: String) -> Result<(), String> {
    state.hearth_add_member(&id, &public_key).await
}

/// Propose de retirer un membre du groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_remove_member(state: S<'_>, id: String, public_key: String) -> Result<(), String> {
    state.hearth_remove_member(&id, &public_key).await
}

/// Quitte le groupe, après avoir attendu (jusqu'à 5 min) que ma dernière partie soit remise à `min(2, autres membres)` membres (sortie immédiate si trop peu sont en ligne pour y arriver, ou si les amis l'ont refusée : `HearthSettings.outbox_failed`). Rejette `{ code: "last_member" | "unreachable" | "outbox_pending" | "orphan_pending" | "other", message? }` : rien n'est supprimé dans ces cas. `force: true` saute l'attente de la file d'envoi (la dernière partie est perdue pour le groupe) et la garde d'une fin de partie non publiée (elle est supprimée avec le monde).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_leave(state: S<'_>, id: String, force: Option<bool>) -> Result<(), LeaveError> {
    state.inner().hearth_leave(&id, force.unwrap_or(false)).await
}

/// Supprime le serveur de ce PC seulement, sans prévenir le groupe : arrête mon serveur, libère les blobs et efface le dossier (choix explicite de l'utilisateur quand personne n'est joignable, jamais un repli automatique).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_forget(state: S<'_>, id: String) -> Result<(), String> {
    state.inner().hearth_forget(&id).await
}

/// Approuve une décision du groupe en attente.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_vote(state: S<'_>, id: String, proposal_id: String) -> Result<(), String> {
    state.hearth_vote(&id, &proposal_id).await
}

/// Propose de continuer sans la version d'un membre absent.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_continue_without(state: S<'_>, id: String, public_key: String) -> Result<(), String> {
    state.hearth_continue_without(&id, &public_key).await
}

/// Propose de passer le groupe à une nouvelle version du modpack.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_pack_update(state: S<'_>, id: String, instance_id: String) -> Result<(), String> {
    state.hearth_pack_update(&id, &instance_id).await
}

/// Restaure une version du monde.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_restore(state: S<'_>, id: String, version_id: String) -> Result<(), String> {
    state.hearth_restore(&id, &version_id).await
}

/// Choisit la version gardée quand le monde a deux versions.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_resolve_fork(state: S<'_>, id: String, version_id: String) -> Result<(), String> {
    state.hearth_resolve_fork(&id, &version_id).await
}

/// Publie une fin de partie non publiée mise de côté (`HearthDetail.orphans`) : une nouvelle `Session`, enfant de la version dont elle est partie (une fourche si le groupe a avancé).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_orphan_publish(state: S<'_>, id: String, orphan_id: String) -> Result<(), String> {
    state.hearth_orphan_publish(&id, &orphan_id).await
}

/// Supprime une fin de partie non publiée mise de côté.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn hearth_orphan_discard(state: S<'_>, id: String, orphan_id: String) -> Result<(), String> {
    state.hearth_orphan_discard(&id, &orphan_id).await
}

/// Garde le serveur ouvert quand le jeu de ce PC se ferme.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_set_background(state: S<'_>, id: String, on: bool) -> Result<(), String> {
    state.hearth_set_background(&id, on)
}

/// État de l'acceptation du CLUF Minecraft (serveur dédié) et son adresse.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_eula(state: S<'_>) -> HearthEula {
    state.hearth_eula()
}

/// Serveurs de groupe activés (fonction expérimentale).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_enabled(state: S<'_>) -> bool {
    state.hearth_enabled()
}

/// Active ou coupe les serveurs de groupe.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_set_enabled(state: S<'_>, enabled: bool) {
    state.hearth_set_enabled(enabled);
}

/// Accepte le CLUF Minecraft pour le serveur dédié.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn hearth_eula_accept(state: S<'_>) {
    state.hearth_eula_accept();
}
