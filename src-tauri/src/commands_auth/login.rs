//! Connexion Microsoft par code d'appareil.

use core_lib::auth::accounts::AccountEntry;
use core_lib::auth::device::DeviceCode;
use core_lib::auth::tokens::StoredTokens;
use core_lib::types::Profile;

use super::clients::{mc_client, ms_client, ms_client_id, xbox_client};
use super::DeviceCodeInfo;
use crate::error::user_msg;
use crate::state::{lock, now_secs, AppState};

impl AppState {
    pub async fn auth_begin_login(&self) -> Result<DeviceCodeInfo, String> {
        let client = ms_client(ms_client_id()?);
        let code = client.begin().await.map_err(|e| user_msg(&e))?;
        let info = DeviceCodeInfo {
            user_code: code.user_code.clone(),
            verification_uri: code.verification_uri.clone(),
            expires_in: code.expires_in,
        };
        *lock(&self.pending_login) = Some(code);
        Ok(info)
    }

    /// Termine la connexion Microsoft : ajoute le compte (ou met à jour celui de même UUID) et le rend actif.
    pub async fn auth_poll_login(&self) -> Result<Profile, String> {
        let code = lock(&self.pending_login).clone().ok_or("aucune connexion en cours : demandez d'abord un code")?;
        let ms = ms_client(ms_client_id()?).poll(&code).await.map_err(|e| user_msg(&e))?;
        // Annulée (ou remplacée par un nouveau code) pendant l'attente : on n'ajoute pas le compte dans le dos de l'utilisateur.
        self.ensure_login_pending(&code)?;
        let xsts = xbox_client().authenticate(&ms.access_token).await.map_err(|e| user_msg(&e))?;
        let session = mc_client().login(&xsts.uhs, &xsts.token).await.map_err(|e| user_msg(&e))?;
        self.ensure_login_pending(&code)?;
        let now = now_secs();
        let entry = AccountEntry::from_stored(StoredTokens {
            ms_refresh_token: ms.refresh_token,
            ms_expires_at: now + ms.expires_in as i64,
            minecraft_token: session.access_token,
            minecraft_expires_at: now + session.expires_in as i64,
            profile: session.profile.clone(),
        });
        let id = entry.id.clone();
        let ((), file) = self.update_accounts(|f| {
            f.upsert(entry);
            f.active = Some(id);
            Ok(())
        })?;
        *lock(&self.pending_login) = None;
        self.publish(&file, true);
        Ok(session.profile)
    }

    /// Vrai tant que `code` est le code d'appareil attendu (ni annulé, ni remplacé par un nouveau).
    pub(super) fn ensure_login_pending(&self, code: &DeviceCode) -> Result<(), String> {
        let pending = lock(&self.pending_login).as_ref().is_some_and(|c| c.device_code == code.device_code);
        if pending {
            Ok(())
        } else {
            Err("connexion annulée".into())
        }
    }

    /// Abandonne la connexion Microsoft en cours : une interrogation encore en vol n'ajoutera aucun compte.
    pub fn auth_cancel_login(&self) {
        *lock(&self.pending_login) = None;
    }
}
