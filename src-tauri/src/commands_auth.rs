//! Commandes d'authentification : comptes multiples (Microsoft par code d'appareil, hors ligne libres), persistés chiffrés.

mod accounts;
mod clients;
mod login;
mod session;

use std::sync::Arc;

use core_lib::auth::accounts::AccountsState;
use core_lib::types::{Error, Profile};
use serde::Serialize;
use tauri::State;

use crate::state::{lock, AppState};

pub use clients::RefreshFailure;

#[derive(Debug, Clone, Serialize, PartialEq, Eq, specta::Type)]
pub struct DeviceCodeInfo {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
}

/// Profil du compte actif, `None` sans session.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn auth_status(state: State<'_, Arc<AppState>>) -> Result<Option<Profile>, String> {
    Ok(state.auth_status_refresh().await)
}

/// Comptes enregistrés et identifiant du compte actif.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn auth_accounts(state: State<'_, Arc<AppState>>) -> Result<AccountsState, String> {
    Ok(state.auth_accounts())
}

/// Tête du skin (PNG 8×8 en data URL) d'un compte Microsoft, `None` si elle est indisponible (hors ligne, pas de
/// skin). Mise en cache pour la session : un seul appel réseau par compte.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn auth_skin_head(uuid: String) -> Result<Option<String>, String> {
    use base64::Engine;
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    let Some(id) = core_lib::skin::normalize_uuid(&uuid) else { return Ok(None) };
    if let Some(hit) = lock(&CACHE).as_ref().and_then(|m| m.get(&id).cloned()) {
        return Ok(hit);
    }
    let head = match core_lib::skin::head_png(&id).await {
        Ok(png) => Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))),
        // Réseau indisponible : pas mis en cache, on réessaiera.
        Err(Error::Network(_)) => return Ok(None),
        Err(_) => None,
    };
    lock(&CACHE).get_or_insert_with(HashMap::new).insert(id, head.clone());
    Ok(head)
}

/// Tête du skin (data URL PNG 8×8) du joueur au pseudo `name`, pour la liste d'amis. `None` si le pseudo est inconnu
/// de Mojang (compte hors ligne) ou le réseau indisponible. Mise en cache pour la session.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn skin_head_by_name(name: String) -> Result<Option<String>, String> {
    use base64::Engine;
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    if !core_lib::skin::valid_name(&name) {
        return Ok(None);
    }
    let key = name.to_ascii_lowercase();
    if let Some(hit) = lock(&CACHE).as_ref().and_then(|m| m.get(&key).cloned()) {
        return Ok(hit);
    }
    let head = match core_lib::skin::head_png_by_name(&name).await {
        Ok(png) => Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))),
        Err(Error::Network(_)) => return Ok(None),
        Err(_) => None,
    };
    lock(&CACHE).get_or_insert_with(HashMap::new).insert(key, head.clone());
    Ok(head)
}

/// Rend le compte actif et renvoie son profil.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn auth_switch(state: State<'_, Arc<AppState>>, id: String) -> Result<Profile, String> {
    state.auth_switch(&id)
}

/// Retire un compte enregistré.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn auth_remove(state: State<'_, Arc<AppState>>, id: String) -> Result<(), String> {
    state.auth_remove(&id)
}

/// Démarre la connexion Microsoft (code d'appareil à saisir sur la page de vérification).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn auth_begin_login(state: State<'_, Arc<AppState>>) -> Result<DeviceCodeInfo, String> {
    state.auth_begin_login().await
}

/// Attend la validation du code d'appareil et renvoie le profil connecté.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn auth_poll_login(state: State<'_, Arc<AppState>>) -> Result<Profile, String> {
    state.auth_poll_login().await
}

/// Abandonne la connexion Microsoft en cours (le code n'est plus attendu ; une validation tardive n'ajoute aucun compte).
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn auth_cancel_login(state: State<'_, Arc<AppState>>) {
    state.auth_cancel_login();
}

/// Déconnecte le compte actif.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn auth_logout(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.auth_logout()
}

/// Crée ou reprend un compte hors ligne au pseudo donné.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn auth_offline_login(state: State<'_, Arc<AppState>>, name: String) -> Result<Profile, String> {
    state.auth_offline_login(&name)
}

#[cfg(test)]
mod tests;
