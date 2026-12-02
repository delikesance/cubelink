//! Renouvellement de la session du compte actif et jeton Minecraft pour lancer le jeu.

use core_lib::auth::accounts::AccountEntry;
use core_lib::auth::device::DeviceCodeClient;
use core_lib::auth::minecraft::MinecraftClient;
use core_lib::auth::refresh::refresh_tokens;
use core_lib::auth::tokens::StoredTokens;
use core_lib::auth::xbox::XboxClient;
use core_lib::types::{Error, Profile};

use super::clients::{
    mc_client, mc_token_usable, ms_client, ms_client_id, xbox_client, RefreshFailure, ACCOUNTS_LOCK,
    MIN_LAUNCH_TOKEN_SECS, MIN_USABLE_TOKEN_SECS, REFRESH_LOCK, REFRESH_MARGIN_SECS, REFRESH_TIMEOUT,
};
use crate::error::user_msg;
use crate::state::{lock, now_secs, AppState};

impl AppState {
    /// Renouvelle la session du compte actif (refresh_token Microsoft puis Xbox, XSTS, Minecraft) et la réenregistre.
    /// Si les jetons sont déjà frais (renouvelés entre-temps), les renvoie tels quels. Messages sans secret.
    /// `mc_margin` : validité minimale exigée du jeton Minecraft pour s'en contenter (sinon on renouvelle).
    pub(crate) async fn refresh_with(
        &self,
        ms: &DeviceCodeClient,
        xbox: &XboxClient,
        mc: &MinecraftClient,
        mc_margin: i64,
    ) -> Result<StoredTokens, RefreshFailure> {
        let _guard = REFRESH_LOCK.lock().await;
        let file = {
            let _g = ACCOUNTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            self.load_accounts().map_err(|e| RefreshFailure::Revoked(user_msg(&e)))?
        };
        let Some(entry) = file.active_entry() else { return Err(RefreshFailure::NoSession) };
        let Some(old) = entry.to_stored() else { return Err(RefreshFailure::NoSession) };
        let id = entry.id.clone();
        let now = now_secs();
        if !old.needs_refresh(now, REFRESH_MARGIN_SECS) && mc_token_usable(old.minecraft_expires_at, now, mc_margin) {
            return Ok(old);
        }
        let new = match tokio::time::timeout(REFRESH_TIMEOUT, refresh_tokens(ms, xbox, mc, &old, now)).await {
            Err(_) => return Err(RefreshFailure::Transient("délai dépassé".into())),
            Ok(Err(Error::Network(_))) => {
                return Err(RefreshFailure::Transient("connexion Internet indisponible".into()))
            }
            Ok(Err(e)) => return Err(RefreshFailure::Revoked(user_msg(&e))),
            Ok(Ok(t)) => t,
        };
        // Le compte a pu changer ou disparaître pendant l'appel réseau : on met à jour celui de cet id, s'il existe.
        let (changed, file) = self
            .update_accounts(|f| {
                let Some(slot) = f.accounts.iter_mut().find(|a| a.id == id) else { return Ok(false) };
                let changed = slot.profile != new.profile;
                *slot = AccountEntry { id: id.clone(), ..AccountEntry::from_stored(new.clone()) };
                Ok(changed)
            })
            .map_err(RefreshFailure::Transient)?;
        if file.active.as_deref() == Some(id.as_str()) {
            if changed {
                self.publish(&file, true);
            } else {
                *lock(&self.profile) = Some(new.profile.clone());
            }
        }
        Ok(new)
    }

    pub(super) async fn refresh_session(&self) -> Result<StoredTokens, RefreshFailure> {
        let ms = ms_client(ms_client_id().map_err(RefreshFailure::Revoked)?);
        self.refresh_with(&ms, &xbox_client(), &mc_client(), REFRESH_MARGIN_SECS).await
    }

    /// Profil du compte actif avec renouvellement transparent : mémoire, sinon jetons valides (ou compte hors ligne),
    /// sinon refresh. `None` seulement si aucun compte n'est actif ou si le renouvellement est refusé (reconnexion
    /// nécessaire) ; en cas d'échec transitoire (hors ligne), le profil stocké est renvoyé et le lancement retentera.
    pub async fn auth_status_refresh(&self) -> Option<Profile> {
        if let Some(p) = lock(&self.profile).clone() {
            return Some(p);
        }
        let file = self.read_accounts();
        let entry = file.active_entry()?;
        let Some(stored) = entry.to_stored() else {
            *lock(&self.profile) = Some(entry.profile.clone());
            return Some(entry.profile.clone());
        };
        if !stored.needs_refresh(now_secs(), REFRESH_MARGIN_SECS) {
            *lock(&self.profile) = Some(stored.profile.clone());
            return Some(stored.profile);
        }
        match self.refresh_session().await {
            Ok(t) => Some(t.profile),
            Err(RefreshFailure::Transient(m)) => {
                tracing::warn!("session : renouvellement reporté ({m})");
                Some(stored.profile)
            }
            Err(_) => None,
        }
    }

    /// Profil actif déjà en mémoire, sinon compte actif hors ligne ou aux jetons encore valides (sans réseau).
    pub fn auth_status(&self) -> Option<Profile> {
        if let Some(p) = lock(&self.profile).clone() {
            return Some(p);
        }
        let file = self.read_accounts();
        let entry = file.active_entry()?;
        let usable = entry.to_stored().is_none_or(|t| !t.needs_refresh(now_secs(), 60));
        if !usable {
            return None;
        }
        *lock(&self.profile) = Some(entry.profile.clone());
        Some(entry.profile.clone())
    }

    /// Jeton Minecraft pour lancer le jeu avec le compte actif (en ligne) : renouvelé dès qu'il reste moins de
    /// `MIN_LAUNCH_TOKEN_SECS`, car le jeu ne le renouvelle pas. Si le renouvellement échoue pour une raison
    /// transitoire (hors ligne), l'ancien jeton est gardé tant qu'il est encore valide.
    pub async fn online_token(&self) -> Result<String, String> {
        let ms = ms_client(ms_client_id().map_err(|_| "session expirée : reconnectez-vous".to_string())?);
        self.online_token_with(&ms, &xbox_client(), &mc_client()).await
    }

    pub(super) async fn online_token_with(
        &self,
        ms: &DeviceCodeClient,
        xbox: &XboxClient,
        mc: &MinecraftClient,
    ) -> Result<String, String> {
        let file = self.read_accounts();
        let Some(entry) = file.active_entry() else { return Err("connectez-vous avant de lancer le jeu".into()) };
        let Some(t) = entry.to_stored() else {
            return Err("ce compte est hors ligne : connectez-vous avec un compte Microsoft pour jouer en ligne".into());
        };
        if mc_token_usable(t.minecraft_expires_at, now_secs(), MIN_LAUNCH_TOKEN_SECS) {
            return Ok(t.minecraft_token);
        }
        match self.refresh_with(ms, xbox, mc, MIN_LAUNCH_TOKEN_SECS).await {
            Ok(t) => Ok(t.minecraft_token),
            Err(RefreshFailure::Transient(m)) => {
                if mc_token_usable(t.minecraft_expires_at, now_secs(), MIN_USABLE_TOKEN_SECS) {
                    tracing::warn!(
                        "session : renouvellement impossible ({m}), jeton Minecraft encore valide réutilisé"
                    );
                    Ok(t.minecraft_token)
                } else {
                    Err(format!("impossible de renouveler la session Minecraft ({m}) : vérifiez la connexion Internet"))
                }
            }
            Err(_) => Err("session expirée : reconnectez-vous".into()),
        }
    }
}
