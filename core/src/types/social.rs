//! Amis, codes et invitations.

use serde::{Deserialize, Serialize};

/// Code ami (`mcl2-…`) : chaîne opaque. Le format est défini par `p2p::friend_code` (tâche N3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct FriendCode(pub String);

/// Code de vérification : 4 groupes de 4 caractères hexadécimaux majuscules (ex. "3F9A · C21B · 77D0 · 5E14").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VerifyCode(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum TrustLevel {
    Ask,
    Always,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Friend {
    /// Clé publique ed25519, hex.
    pub public_key: String,
    /// Pseudo Minecraft déclaré (non vérifié).
    pub name: String,
    pub trust: TrustLevel,
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct FriendRequest {
    pub public_key: String,
    pub name: String,
    pub verify_code: VerifyCode,
    pub received_at: i64,
}

/// Invitation reçue d'un ami à rejoindre son monde (file en mémoire, jamais persistée).
/// Dates en secondes depuis l'epoch Unix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Invite {
    pub id: String,
    pub public_key: String,
    pub name: String,
    pub world_name: String,
    pub minecraft: String,
    pub received_at: i64,
    pub expires_at: i64,
    /// Modpack (instance) de l'ami, si son launcher l'envoie.
    #[serde(default)]
    pub pack: Option<String>,
    /// Icône du monde (`data:image/png;base64,…`), contrôlée à la réception.
    #[serde(default)]
    pub world_icon: Option<String>,
}

// ---------- Hearth : serveurs de groupe (docs/hearth.md, docs/contrats.md) ----------
