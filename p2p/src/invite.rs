//! Invitation à rejoindre le monde d'un ami, ALPN `cubelink/invite/1`.
//!
//! Protocole minuscule, sans donnée personnelle (même esprit que `presence.rs`) : l'émetteur ouvre un flux
//! bidirectionnel, écrit un JSON `{world_name, minecraft, expires_at, pack?, icon?}` (au plus `MAX_INVITE_BYTES`) puis
//! termine son flux ; le récepteur répond un octet `ACK` s'il a pris l'invitation en compte.
//!
//! Sécurité : l'émetteur est `conn.remote_id()` (jamais le contenu du message) ; un non-ami est refusé sans
//! un octet de réponse ; message borné, valide ou rejeté ; au plus une invitation par ami et par
//! `min_interval` (anti-spam, la suivante est ignorée).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::presence::{FriendLookup, PeerKey};

/// ALPN du protocole d'invitation.
pub const INVITE_ALPN: &[u8] = b"cubelink/invite/1";
/// Taille maximale du message (octets) : l'icône du monde (PNG en base64) en prend l'essentiel.
pub const MAX_INVITE_BYTES: usize = 16 * 1024;
/// Taille maximale acceptée par les versions précédentes (sans icône) : au-delà, elles refusent le message.
pub const LEGACY_INVITE_BYTES: usize = 1024;
/// Longueur maximale de l'icône en base64.
pub const MAX_ICON_CHARS: usize = 14 * 1024;
/// Intervalle minimal entre deux invitations acceptées d'un même ami.
pub const DEFAULT_MIN_INTERVAL: Duration = Duration::from_secs(10);
const MAX_WORLD_CHARS: usize = 64;
const MAX_MC_CHARS: usize = 32;
const ACK: u8 = 1;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

const CLOSE_DENIED: u32 = 1;
const CLOSE_BAD: u32 = 2;

/// Contenu d'une invitation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteMessage {
    pub world_name: String,
    pub minecraft: String,
    /// Secondes depuis l'epoch Unix.
    pub expires_at: i64,
    /// Annule les invitations précédentes de l'émetteur (il ne partage plus son monde).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revoke: bool,
    /// Nom du modpack (instance) de l'émetteur.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    /// Icône du monde : PNG en base64 (standard). Contrôlée par le récepteur (format, dimensions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl InviteMessage {
    /// Annulation (sans texte) des invitations déjà envoyées.
    pub fn revocation() -> Self {
        Self {
            world_name: String::new(),
            minecraft: String::new(),
            expires_at: 0,
            revoke: true,
            pack: None,
            icon: None,
        }
    }

    /// Texte sans caractère de contrôle, non vide, borné (le contenu vient d'un pair : pas de confiance).
    pub fn validate(&self) -> Result<(), String> {
        if self.revoke {
            return Ok(());
        }
        let ok =
            |s: &str, max: usize| !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control);
        if !ok(&self.world_name, MAX_WORLD_CHARS) {
            return Err("nom de monde invalide".into());
        }
        if !ok(&self.minecraft, MAX_MC_CHARS) {
            return Err("version de Minecraft invalide".into());
        }
        if self.pack.as_deref().is_some_and(|p| !ok(p, MAX_WORLD_CHARS)) {
            return Err("nom de modpack invalide".into());
        }
        let b64 = |s: &str| {
            !s.is_empty()
                && s.len() <= MAX_ICON_CHARS
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
        };
        if self.icon.as_deref().is_some_and(|i| !b64(i)) {
            return Err("icône invalide".into());
        }
        Ok(())
    }
}

/// Décode et valide un message d'invitation (octets reçus du réseau).
pub fn parse_invite(bytes: &[u8]) -> Result<InviteMessage, String> {
    if bytes.len() > MAX_INVITE_BYTES {
        return Err("message trop gros".into());
    }
    let m: InviteMessage = serde_json::from_slice(bytes).map_err(|_| "message invalide".to_string())?;
    m.validate()?;
    Ok(m)
}

/// Destinataire des invitations (appelé de façon synchrone, ne doit pas bloquer) : clé de l'émetteur + message.
pub type InviteSink = Arc<dyn Fn(PeerKey, InviteMessage) + Send + Sync>;

/// Côté serveur : à enregistrer dans le `Router` sous [`INVITE_ALPN`].
#[derive(Clone)]
pub struct InviteHandler {
    friends: Arc<dyn FriendLookup>,
    sink: InviteSink,
    min_interval: Duration,
    last: Arc<Mutex<HashMap<PeerKey, Instant>>>,
}

impl std::fmt::Debug for InviteHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InviteHandler")
    }
}

impl InviteHandler {
    pub fn new(friends: Arc<dyn FriendLookup>, sink: InviteSink) -> Self {
        Self::with_interval(friends, sink, DEFAULT_MIN_INTERVAL)
    }

    pub fn with_interval(friends: Arc<dyn FriendLookup>, sink: InviteSink, min_interval: Duration) -> Self {
        Self { friends, sink, min_interval, last: Arc::default() }
    }

    /// Vrai (et date retenue) si cet ami n'a pas déjà invité il y a moins de `min_interval`.
    fn allow(&self, key: PeerKey) -> bool {
        let now = Instant::now();
        let mut last = crate::util::lock(&self.last);
        last.retain(|_, t| now.duration_since(*t) < self.min_interval);
        if last.contains_key(&key) {
            return false;
        }
        last.insert(key, now);
        true
    }
}

impl ProtocolHandler for InviteHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let key: PeerKey = *conn.remote_id().as_bytes();
        if !self.friends.is_friend(&key) {
            conn.close(CLOSE_DENIED.into(), b"");
            return Ok(());
        }
        let served = async {
            let (mut send, mut recv) = conn.accept_bi().await.ok()?;
            let bytes = recv.read_to_end(MAX_INVITE_BYTES).await.ok()?;
            let msg = parse_invite(&bytes).ok()?;
            // Une annulation n'est pas limitée (elle réduit l'état chez l'ami) ; une invitation l'est.
            if !msg.revoke && !self.allow(key) {
                return None;
            }
            (self.sink)(key, msg);
            send.write_all(&[ACK]).await.ok()?;
            send.finish().ok()?;
            // Laisse à l'émetteur le temps de lire l'accusé avant de fermer.
            let _ = timeout(IO_TIMEOUT, conn.closed()).await;
            Some(())
        };
        match timeout(IO_TIMEOUT * 2, served).await {
            Ok(Some(())) => {}
            Ok(None) => conn.close(CLOSE_BAD.into(), b""),
            Err(_) => conn.close(CLOSE_BAD.into(), b""),
        }
        Ok(())
    }
}

/// Envoie une invitation à `addr` ; Ok seulement si l'ami l'a prise en compte (accusé reçu).
pub async fn send_invite(
    endpoint: &Endpoint,
    addr: impl Into<EndpointAddr>,
    msg: &InviteMessage,
) -> Result<(), String> {
    msg.validate()?;
    let addr: EndpointAddr = addr.into();
    match send_once(endpoint, addr.clone(), msg).await {
        // Une version précédente refuse un message de plus de 1 Kio sans répondre : on renvoie sans l'icône
        // (son limiteur de débit n'a pas compté la tentative refusée).
        Err(SendError::NoAck) if msg.icon.is_some() => {
            let bare = InviteMessage { icon: None, ..msg.clone() };
            if serde_json::to_vec(&bare).map_or(true, |b| b.len() > LEGACY_INVITE_BYTES) {
                return Err(SendError::NoAck.to_string());
            }
            send_once(endpoint, addr, &bare).await.map_err(|e| e.to_string())
        }
        r => r.map_err(|e| e.to_string()),
    }
}

#[derive(Debug)]
enum SendError {
    Unreachable,
    Failed,
    NoAck,
    Other(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unreachable => "l'ami est injoignable",
            Self::Failed => "envoi impossible",
            Self::NoAck => "l'ami n'a pas pu recevoir l'invitation (trop d'invitations ou pas ami)",
            Self::Other(s) => s,
        })
    }
}

async fn send_once(endpoint: &Endpoint, addr: EndpointAddr, msg: &InviteMessage) -> Result<(), SendError> {
    let body = serde_json::to_vec(msg).map_err(|_| SendError::Other("message invalide".into()))?;
    if body.len() > MAX_INVITE_BYTES {
        return Err(SendError::Other("message trop gros".into()));
    }
    let work = async {
        let conn = endpoint.connect(addr, INVITE_ALPN).await.map_err(|_| SendError::Unreachable)?;
        let res = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(|_| SendError::Unreachable)?;
            send.write_all(&body).await.map_err(|_| SendError::Failed)?;
            send.finish().map_err(|_| SendError::Failed)?;
            let mut ack = [0u8; 1];
            match recv.read_exact(&mut ack).await {
                Ok(()) if ack[0] == ACK => Ok(()),
                _ => Err(SendError::NoAck),
            }
        }
        .await;
        conn.close(0u32.into(), b"");
        res
    };
    timeout(Duration::from_secs(15), work).await.map_err(|_| SendError::Unreachable)?
}

#[cfg(test)]
mod tests;
