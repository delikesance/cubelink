//! Tâche N7 : protocole d'ajout d'ami à double sens, ALPN `cubelink/friend/1`.
//!
//! Un flux bidirectionnel QUIC par demande, messages à longueur préfixée (u32 BE, 4 Kio max).
//! Chaque message est signé (ed25519) sur `domaine | corps` et vérifié avant tout effet de bord.
//!
//! ```text
//! A -> B  REQUEST (A, B, ts, nom, H(A|nonce_A), jeton) engagement de A + jeton du code ami de B
//! B -> A  COMMIT  (B, A, ts, H_A, H(B|nonce_B))      engagement de B (session = H(H_A|H_B))
//! A -> B  REVEAL  (nonce_A)                          seulement après l'engagement de B
//! B -> A  REVEAL  (nonce_B)                          seulement après vérification de H_A
//! ```
//! Le jeton (16 octets, dans le corps signé) est celui du code ami de B : B le compare à son jeton courant
//! AVANT toute admission (ni quota, ni entrée « vu », ni événement). Absent (ancienne version) ou périmé
//! (code régénéré), B ferme la connexion avec le code applicatif [`TOKEN_REFUSED`] : A affiche alors « ce
//! code ami n'est plus valide ». Un ami déjà accepté n'est pas concerné (contrôlé avant le jeton).
//! Les deux côtés calculent `verify_code(...)`. B range alors la demande (`upsert_request`, sens
//! `In`, aucun ami) et prévient l'UI ; le flux reste ouvert jusqu'à la décision de B :
//! `DECISION` signée (acceptation ou refus). A crée l'ami à la réception d'une acceptation valide ;
//! B le crée dans `accept`. Fermeture du flux par A, ou expiration : la demande est retirée.

mod outgoing;
mod respond;
mod service;
mod state;
#[cfg(test)]
mod tests;
mod wire;

pub use respond::FriendHandler;
pub use service::FriendService;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use core_lib::types::{Error, Friend, FriendRequest, Result};

/// ALPN du protocole d'ajout d'ami.
pub const ALPN: &[u8] = b"cubelink/friend/1";
/// Taille maximale d'un message (corps + signature), en octets.
pub const MAX_FRAME: usize = 4096;
/// Écart d'horodatage toléré (anti-rejeu), en secondes.
pub const MAX_SKEW_SECS: u64 = 300;

const SIG_LEN: usize = 64;
const HEADER_LEN: usize = 1 + 32 + 32 + 8;
const MAX_NAME_CHARS: usize = 64;
const SIGN_DOMAIN: &[u8] = b"cubelink/friend/sig/v1";
const COMMIT_DOMAIN: &[u8] = b"cubelink/friend/commit/v1";
const SESSION_DOMAIN: &[u8] = b"cubelink/friend/session/v1";
const MAX_SEEN: usize = 4096;

/// REQUEST d'une ancienne version (sans jeton) : décodé seulement pour être refusé proprement.
const K_REQUEST: u8 = 1;
/// REQUEST portant le jeton du code ami.
const K_REQUEST_V2: u8 = 5;
const K_COMMIT: u8 = 2;
const K_REVEAL: u8 = 3;
const K_DECISION: u8 = 4;

/// Code de fermeture applicatif : le jeton du code ami est absent ou périmé.
pub const TOKEN_REFUSED: u32 = 2;
const TOKEN_REFUSED_REASON: &[u8] = b"code ami perime";
/// Code de fermeture applicatif : le demandeur a annulé sa demande (distinct de `TOKEN_REFUSED`).
const CANCELLED: u32 = 3;
/// Code de fermeture applicatif : l'ami nous envoie aussi une demande, c'est la sienne qui est gardée.
const CROSSED: u32 = 4;
const CROSSED_REASON: &[u8] = b"demandes croisees";
/// Pause entre deux tentatives de connexion pendant la composition : doublée à chaque échec, plafonnée.
const DIAL_PAUSE: Duration = Duration::from_secs(2);
const DIAL_PAUSE_MAX: Duration = Duration::from_secs(10);
/// Fréquence à laquelle une tentative en cours vérifie qu'elle n'a pas été annulée.
const DIAL_CHECK: Duration = Duration::from_millis(200);
/// Notre demande cède devant celle de l'ami, envoyée au même moment.
pub const CROSSED_MSG: &str = "Ton ami t'a envoyé sa demande en même temps : elle t'attend dans tes demandes d'ami. Compare le code de vérification, puis accepte-la.";
/// Ami resté injoignable pendant toute la fenêtre de composition.
pub const UNREACHABLE_MSG: &str = "Ton ami est injoignable pour l'instant (hors ligne, ou un pare-feu bloque Cubelink chez lui). Demande-lui de coller ton code et d'envoyer sa demande en même temps que toi : vos deux demandes s'ouvriront le passage.";
/// Message montré à l'utilisateur quand l'hôte refuse notre jeton.
pub const STALE_CODE_MSG: &str = "Ce code ami n'est plus valide : demande à ton ami de te renvoyer son code actuel.";

/// Événements pour l'UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FriendEvent {
    /// Demande reçue et vérifiée (code de vérification calculé), en attente de décision.
    IncomingRequest(FriendRequest),
    /// Notre demande a été acceptée : l'ami est créé.
    Accepted(Friend),
    /// Notre demande a été refusée (clé publique hex du pair).
    Refused(String),
    /// Une demande reçue a été retirée sans décision de l'utilisateur (l'ami a fermé son flux ou le délai
    /// de décision est écoulé) : clé publique hex du demandeur. L'interface retire la carte.
    RequestRemoved(String),
    /// Notre demande envoyée est restée sans réponse (délai écoulé, ou l'autre côté a coupé) : clé publique hex
    /// du pair. Jamais émis après une annulation volontaire.
    Expired(String),
}

pub type EventSink = Arc<dyn Fn(FriendEvent) + Send + Sync>;

/// Limites et délais.
#[derive(Debug, Clone)]
pub struct FriendConfig {
    /// Demandes entrantes simultanées (en cours ou en attente de décision), tous pairs confondus.
    /// Borne les demandes en attente de la décision de l'utilisateur (jusqu'à `decision_ttl`).
    pub max_pending_total: usize,
    /// Demandes acceptées par pair et par fenêtre.
    pub max_requests_per_peer: usize,
    pub rate_window: Duration,
    /// Plafond de demandes stockées dans la base (au-delà : rejet silencieux).
    pub max_stored_requests: usize,
    /// Poignées de main simultanées (CPU). Le créneau n'est tenu que pendant l'échange des messages
    /// (jusqu'au REVEAL), jamais pendant l'attente de la décision : sinon il borne les demandes en attente.
    pub max_concurrent_handshakes: usize,
    /// Délai par message.
    pub io_timeout: Duration,
    /// Durée d'attente de la décision de l'utilisateur.
    pub decision_ttl: Duration,
    /// Durée pendant laquelle une demande recompose un ami injoignable (adresse pas encore trouvée dans la DHT,
    /// pare-feu fermé) : assez pour que l'ami, prévenu, envoie la sienne et que les deux se croisent.
    pub dial_window: Duration,
}

impl Default for FriendConfig {
    fn default() -> Self {
        Self {
            max_pending_total: 64,
            max_requests_per_peer: 3,
            rate_window: Duration::from_secs(3600),
            max_stored_requests: 1000,
            max_concurrent_handshakes: 32,
            io_timeout: Duration::from_secs(15),
            decision_ttl: Duration::from_secs(600),
            dial_window: Duration::from_secs(120),
        }
    }
}

fn net(e: impl fmt::Debug) -> Error {
    Error::Network(format!("{e:?}"))
}

fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(Error::Invalid("nom Minecraft invalide".into()));
    }
    Ok(())
}

// ---------- messages ----------
