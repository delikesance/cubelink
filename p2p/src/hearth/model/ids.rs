//! Identifiant de groupe et pack figé.

use std::fmt;

use core_lib::types::{Loader, LoaderSpec};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{decode_array, is_hash_hex, text_ok, ModelError, MAX_LOADER_VERSION_CHARS, MAX_MC_CHARS};

/// Identifiant d'un groupe : 16 octets aléatoires (hexadécimal dans les noms de fichiers et le JSON).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub [u8; 16]);

impl GroupId {
    /// Nouvel identifiant aléatoire.
    pub fn random() -> Self {
        use rand::Rng;
        let mut b = [0u8; 16];
        rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut b);
        Self(b)
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Décode 32 caractères hexadécimaux (casse indifférente).
    pub fn from_hex(s: &str) -> Option<Self> {
        decode_array::<16>(s).ok().map(Self)
    }
}

impl fmt::Display for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupId({})", self.to_hex())
    }
}

impl Serialize for GroupId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for GroupId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let s = String::deserialize(d)?;
        decode_array::<16>(&s).map(Self).map_err(D::Error::custom)
    }
}

/// Modpack épinglé par le groupe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackPin {
    /// Empreinte SHA-256 du manifeste (64 caractères hexadécimaux minuscules).
    pub manifest_hash: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
}

impl PackPin {
    /// Valide les champs (le contenu vient d'un pair).
    pub fn validate(&self) -> Result<(), ModelError> {
        if !is_hash_hex(&self.manifest_hash) {
            return Err(ModelError::InvalidPack("empreinte du manifeste"));
        }
        if !text_ok(&self.minecraft, MAX_MC_CHARS) {
            return Err(ModelError::InvalidPack("version de Minecraft"));
        }
        let v = &self.loader.version;
        let version_ok = if self.loader.loader == Loader::Vanilla {
            v.chars().count() <= MAX_LOADER_VERSION_CHARS && !v.chars().any(char::is_control)
        } else {
            text_ok(v, MAX_LOADER_VERSION_CHARS)
        };
        if !version_ok {
            return Err(ModelError::InvalidPack("version du loader"));
        }
        Ok(())
    }
}
