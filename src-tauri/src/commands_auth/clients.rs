//! Clients Microsoft, Xbox et Minecraft, marges de validité des jetons et verrous de renouvellement.

use core_lib::auth::device::DeviceCodeClient;
use core_lib::auth::minecraft::MinecraftClient;
use core_lib::auth::xbox::XboxClient;

/// Marge de validité exigée du jeton Minecraft au lancement du jeu : le jeu ne le renouvelle pas, et un jeton qui
/// expire en pleine partie fait refuser toute connexion à un serveur en `online-mode` (monde LAN d'un ami compris).
/// Le jeton dure 24 h : au pire un aller-retour réseau par jour.
pub(super) const MIN_LAUNCH_TOKEN_SECS: i64 = 4 * 3600;

/// Marge minimale en dessous de laquelle un jeton n'est plus utilisable du tout (repli hors ligne).
pub(super) const MIN_USABLE_TOKEN_SECS: i64 = 30;

/// Marge habituelle de renouvellement (statut du compte, démarrage).
pub(super) const REFRESH_MARGIN_SECS: i64 = 60;

/// Vrai si le jeton Minecraft est encore valide au-delà de `margin` secondes. Seul ce jeton compte ici : le jeton
/// Microsoft (~1 h) sert à renouveler, pas à jouer.
pub(super) fn mc_token_usable(minecraft_expires_at: i64, now: i64, margin: i64) -> bool {
    minecraft_expires_at > now.saturating_add(margin)
}

/// Identifiant d'application Azure public par défaut (n'est pas un secret).
pub(super) const DEFAULT_MS_CLIENT_ID: &str = "d5b2e079-2c2c-4ade-9dab-1c1eb204162a";

/// Identifiant d'application Azure : variable d'exécution, sinon valeur de compilation, sinon défaut.
pub(super) fn ms_client_id() -> Result<String, String> {
    Ok(std::env::var("CUBELINK_MS_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("CUBELINK_MS_CLIENT_ID").map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MS_CLIENT_ID.to_string()))
}

pub(super) fn ms_client(client_id: String) -> DeviceCodeClient {
    match &crate::test_hooks::hooks().auth_ms {
        Some(u) => DeviceCodeClient::with_base_url(client_id, u.clone()),
        None => DeviceCodeClient::new(client_id),
    }
}

pub(super) fn xbox_client() -> XboxClient {
    let h = crate::test_hooks::hooks();
    if h.auth_xbox.is_none() && h.auth_xsts.is_none() {
        return XboxClient::new();
    }
    XboxClient::with_base_urls(
        h.auth_xbox.clone().unwrap_or_else(|| core_lib::auth::xbox::DEFAULT_USER_URL.to_string()),
        h.auth_xsts.clone().unwrap_or_else(|| core_lib::auth::xbox::DEFAULT_XSTS_URL.to_string()),
    )
}

pub(super) fn mc_client() -> MinecraftClient {
    match &crate::test_hooks::hooks().auth_mc {
        Some(u) => MinecraftClient::with_base_url(u.clone()),
        None => MinecraftClient::new(),
    }
}

/// Durée maximale d'un renouvellement de session (chaîne Microsoft + Xbox + Minecraft).
pub(super) const REFRESH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Un seul renouvellement à la fois : le `refresh_token` peut tourner (usage unique) côté Microsoft.
pub(super) static REFRESH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Échec d'un renouvellement de session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshFailure {
    /// Aucune session Microsoft stockée.
    NoSession,
    /// Échec transitoire (réseau, délai, service indisponible) : la session stockée reste valable pour un autre essai.
    Transient(String),
    /// Jeton révoqué ou expiré : il faut refaire la connexion.
    Revoked(String),
}

/// Sérialise les lectures-modifications-écritures du fichier des comptes (jamais tenu pendant un `await`).
pub(super) static ACCOUNTS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
