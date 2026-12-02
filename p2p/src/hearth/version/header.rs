//! Identité, en-tête et signature d'une version.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use super::{BlobHash, MAX_TOTAL_SIZE, VERSION_DOMAIN};
use crate::hearth::model::{
    decode_array, hex_bytes, is_hash_hex, sign_domain, verify_domain, GroupId, HearthSigner, Sig,
};
use crate::presence::PeerKey;

/// Identifiant d'une version : BLAKE3 de l'encodage canonique de son en-tête.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VersionId(pub [u8; 32]);

impl VersionId {
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Décode 64 caractères hexadécimaux.
    pub fn from_hex(s: &str) -> Option<Self> {
        decode_array::<32>(s).ok().map(Self)
    }
}

impl fmt::Display for VersionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for VersionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VersionId({})", &self.to_hex()[..12])
    }
}

impl Serialize for VersionId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for VersionId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let s = String::deserialize(d)?;
        decode_array::<32>(&s).map(Self).map_err(D::Error::custom)
    }
}

/// Nature d'une version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VersionKind {
    /// Fin d'une partie.
    Session,
    /// Point de reprise pendant une partie.
    Checkpoint,
    /// Nouvelle version dont le contenu est celui d'une ancienne (`from`) ; rien n'est supprimé.
    Restore { from: VersionId },
}

/// Position d'une version dans l'histoire du groupe, pour comparer « qui a le plus récent ».
/// L'ordre est celui de `(epoch, number)` : une époque plus récente l'emporte toujours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VersionPoint {
    pub epoch: u64,
    pub number: u64,
}

/// En-tête d'une version du monde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionHeader {
    pub group_id: GroupId,
    /// 1 pour la première version ; `parent.number + 1` ensuite.
    pub number: u64,
    pub parent: Option<VersionId>,
    pub epoch: u64,
    #[serde(with = "hex_bytes")]
    pub author: PeerKey,
    /// Empreinte SHA-256 du manifeste du modpack avec lequel le monde a été joué (64 hexadécimaux minuscules).
    pub pack_hash: String,
    /// Secondes depuis l'epoch Unix (déclaratif : l'horloge de l'auteur).
    pub created_at: u64,
    /// Temps de jeu de la session, en secondes.
    pub played_secs: u64,
    pub kind: VersionKind,
    /// Collection de blobs du monde (`chemin relatif → blob`).
    #[serde(with = "hex_bytes")]
    pub collection: BlobHash,
    pub total_size: u64,
}

impl VersionHeader {
    /// Encodage canonique (voir l'en-tête du module).
    pub fn canonical(&self) -> Vec<u8> {
        // Chaînes, entiers et énumérations : la sérialisation ne peut pas échouer.
        serde_json::to_vec(self).expect("sérialisation JSON de types simples")
    }

    pub fn id(&self) -> VersionId {
        VersionId(*blake3::hash(&self.canonical()).as_bytes())
    }

    pub fn point(&self) -> VersionPoint {
        VersionPoint { epoch: self.epoch, number: self.number }
    }

    /// Cohérence interne de l'en-tête (le contenu vient d'un pair).
    pub fn validate(&self) -> Result<(), VersionError> {
        let bad = |m: &'static str| Err(VersionError::Invalid(m));
        match self.parent {
            None if self.number != 1 => return bad("une version sans parent porte le numéro 1"),
            None if self.epoch != 0 => return bad("une version sans parent est de l'époque 0"),
            Some(_) if self.number < 2 => return bad("numéro de version trop petit pour avoir un parent"),
            _ => {}
        }
        if !is_hash_hex(&self.pack_hash) {
            return bad("empreinte du modpack");
        }
        if self.total_size > MAX_TOTAL_SIZE {
            return bad("taille totale");
        }
        if let (VersionKind::Restore { from }, Some(parent)) = (self.kind, self.parent) {
            // Restaurer la version parent ne change rien : ce n'est pas une restauration.
            if from == parent {
                return bad("restauration de la version parente");
            }
        }
        if matches!(self.kind, VersionKind::Restore { .. }) && self.parent.is_none() {
            return bad("une restauration a un parent");
        }
        Ok(())
    }
}

/// En-tête signé par son auteur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedVersion {
    pub header: VersionHeader,
    pub sig: Sig,
}

impl SignedVersion {
    /// Signe un en-tête. L'auteur déclaré doit être le signataire.
    pub fn sign(signer: &dyn HearthSigner, header: VersionHeader) -> Result<Self, VersionError> {
        if header.author != signer.peer_key() {
            return Err(VersionError::BadSignature);
        }
        header.validate()?;
        let sig = sign_domain(signer, VERSION_DOMAIN, &header.canonical());
        Ok(Self { header, sig })
    }

    pub fn id(&self) -> VersionId {
        self.header.id()
    }

    /// La signature est celle de `header.author` sur cet en-tête.
    pub fn verify(&self) -> bool {
        verify_domain(&self.header.author, VERSION_DOMAIN, &self.header.canonical(), &self.sig)
    }
}

/// Erreurs d'insertion dans le graphe (messages affichables).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VersionError {
    #[error("en-tête de version invalide : {0}")]
    Invalid(&'static str),
    #[error("signature de version invalide")]
    BadSignature,
    #[error("version d'un autre groupe")]
    WrongGroup,
    #[error("l'auteur de la version n'est pas membre du groupe")]
    NotMember,
    #[error("version d'une époque inconnue (époque {version}, groupe à l'époque {current})")]
    FutureEpoch { version: u64, current: u64 },
    #[error("version parente inconnue : {0}")]
    ParentUnknown(VersionId),
    #[error("numéro de version {got} au lieu de {expected}")]
    BadNumber { expected: u64, got: u64 },
    #[error("l'époque de la version ne suit pas celle de son parent")]
    BadEpoch,
    #[error("le contenu d'une restauration ne correspond pas à la version restaurée")]
    RestoreMismatch,
    #[error("trop de versions dans le graphe")]
    TooManyVersions,
}
