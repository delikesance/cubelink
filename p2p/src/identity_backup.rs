//! Sauvegarde chiffrée de l'identité (`.cubelink-id`) : export, import par phrase de passe, application au démarrage.
//!
//! # Format v1 (durable : ne jamais changer le sens d'un champ, ajouter une version)
//!
//! ```text
//! offset  taille  contenu
//!   0       4     magic « CLID »
//!   4       1     version du format (1)
//!   5       1     KDF (1 = Argon2id v1.3)
//!   6       4     m_cost en Kio (u32 LE)
//!  10       4     t_cost (u32 LE)
//!  14       4     parallélisme (u32 LE)
//!  18      16     sel
//!  34      24     nonce XChaCha20-Poly1305
//!  58       …     texte chiffré + étiquette Poly1305 (16 octets)
//! ```
//!
//! L'en-tête entier (octets 0 à 57) est l'AAD : altérer un paramètre fait échouer l'authentification. La clé de
//! 32 octets vient d'Argon2id sur la phrase de passe (normalisée NFKC). Le clair est un JSON
//! [`BackupPayload`] ; les champs inconnus sont ignorés, ce qui permet d'ajouter plus tard les clés de groupe Hearth
//! sans changer la version du conteneur.
//!
//! Une mauvaise phrase de passe et un fichier altéré sont indistinguables (l'AEAD ne les sépare pas) : même erreur.
//!
//! # Import
//!
//! Aucun remplacement à chaud : l'identité et la base des amis sont tenues par le réseau et par Hearth. [`stage_import`]
//! déchiffre, valide et dépose le résultat dans `import-pending/` ; [`apply_pending_import`] l'applique au démarrage
//! suivant, avant l'ouverture de l'identité. L'existant est gardé en `*.bak-<horodatage>`.

mod apply;
mod crypto;
mod export;
mod stage;
#[cfg(test)]
mod tests;

pub use apply::apply_pending_import;
pub use crypto::decrypt_backup;
pub use export::{export_identity, export_identity_with};
pub use stage::{has_pending_import, stage_import};

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// Nom du dossier d'import en attente, dans le dossier `p2p`.
pub const PENDING_DIR: &str = "import-pending";

const MAGIC: &[u8; 4] = b"CLID";
const FORMAT_VERSION: u8 = 1;
const KDF_ARGON2ID: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = 4 + 1 + 1 + 4 + 4 + 4 + SALT_LEN + NONCE_LEN;
const TAG_LEN: usize = 16;
/// Taille maximale acceptée à la lecture : une sauvegarde fait quelques Kio.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Longueur minimale de la phrase de passe, imposée à l'export seulement.
pub const MIN_PASSPHRASE_CHARS: usize = 8;

const KEY_FILE: &str = "identity.key";
const DB_FILE: &str = "friends.db";
const STAMP_FILE: &str = "stamp";

/// Coût d'Argon2id, écrit dans le fichier. Les bornes à la lecture empêchent un fichier hostile de réclamer
/// des gigaoctets de mémoire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub parallelism: u32,
}

impl KdfParams {
    /// 64 Mio, 3 passes, 1 voie : de l'ordre de 0,3 s sur un PC récent, coûteux à forcer.
    pub const DEFAULT: KdfParams = KdfParams { m_cost_kib: 64 * 1024, t_cost: 3, parallelism: 1 };
    const MAX_M_COST_KIB: u32 = 256 * 1024;
    const MAX_T_COST: u32 = 10;
    const MAX_PARALLELISM: u32 = 4;

    fn within_bounds(&self) -> bool {
        self.m_cost_kib <= Self::MAX_M_COST_KIB
            && self.t_cost <= Self::MAX_T_COST
            && self.parallelism <= Self::MAX_PARALLELISM
    }
}

/// Erreurs de sauvegarde et de restauration, avec un message affichable tel quel.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("La phrase de passe est trop courte : {MIN_PASSPHRASE_CHARS} caractères au minimum.")]
    WeakPassphrase,
    #[error("Ce fichier n'est pas une sauvegarde d'identité Cubelink.")]
    NotABackup,
    #[error("Cette sauvegarde vient d'une version plus récente de Cubelink : mets Cubelink à jour pour la restaurer.")]
    UnsupportedVersion(u8),
    #[error("Phrase de passe incorrecte, ou fichier abîmé.")]
    BadPassphraseOrCorrupt,
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Io(String),
}

fn io(what: &str, e: impl fmt::Display) -> BackupError {
    BackupError::Io(format!("{what} : {e}"))
}

/// Contenu clair d'une sauvegarde. Contient la clé secrète : jamais de `Debug` détaillé, mémoire effacée à la chute.
#[derive(Serialize, Deserialize, Default)]
pub struct BackupPayload {
    /// Clé secrète ed25519 (32 octets) en hexadécimal.
    #[serde(default)]
    pub identity_key: String,
    /// Clé publique correspondante, pour contrôler la cohérence après déchiffrement.
    #[serde(default)]
    pub public_key: String,
    /// Secondes depuis l'époque Unix à la création.
    #[serde(default)]
    pub created_at: u64,
    /// Image SQLite de `friends.db` (base64), si présente.
    #[serde(default)]
    pub friends_db: Option<String>,
}

impl fmt::Debug for BackupPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupPayload")
            .field("public_key", &self.public_key)
            .field("identity_key", &"<masquée>")
            .field("friends_db", &self.friends_db.as_ref().map(|d| d.len()))
            .finish()
    }
}

impl Drop for BackupPayload {
    fn drop(&mut self) {
        self.identity_key.zeroize();
    }
}
