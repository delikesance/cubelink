//! Encodages serde : tableaux et ensembles de clés en hexadécimal, listes de signatures.

use super::{Sig, MAX_MEMBERS};

// ---------------------------------------------------------------------------------------------------------
// Sérialisation hexadécimale (clés, empreintes, signatures)
// ---------------------------------------------------------------------------------------------------------

/// Décode exactement `N` octets depuis du hexadécimal.
pub(crate) fn decode_array<const N: usize>(s: &str) -> Result<[u8; N], &'static str> {
    if s.len() != 2 * N {
        return Err("longueur hexadécimale invalide");
    }
    let bytes = hex::decode(s).map_err(|_| "hexadécimal invalide")?;
    bytes.try_into().map_err(|_| "longueur hexadécimale invalide")
}

/// `#[serde(with = "hex_bytes")]` : tableau d'octets de taille fixe en chaîne hexadécimale minuscule.
pub(crate) mod hex_bytes {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer, const N: usize>(b: &[u8; N], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(b))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(d: D) -> Result<[u8; N], D::Error> {
        let s = String::deserialize(d)?;
        super::decode_array::<N>(&s).map_err(D::Error::custom)
    }
}

/// `#[serde(with = "hex_key_set")]` : ensemble de clés, tableau JSON de chaînes hexadécimales triées.
pub(crate) mod hex_key_set {
    use std::collections::BTreeSet;

    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::presence::PeerKey;

    pub fn serialize<S: Serializer>(set: &BTreeSet<PeerKey>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(set.iter().map(hex::encode))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeSet<PeerKey>, D::Error> {
        let raw = Vec::<String>::deserialize(d)?;
        if raw.len() > super::MAX_MEMBERS {
            return Err(D::Error::custom("trop de clés"));
        }
        let mut out = BTreeSet::new();
        for h in &raw {
            let key = super::decode_array::<32>(h).map_err(D::Error::custom)?;
            if !out.insert(key) {
                return Err(D::Error::custom("clé en double"));
            }
        }
        Ok(out)
    }
}

/// `#[serde(with = "sig_list")]` : liste de couples `[clé, signature]` en hexadécimal (au plus `MAX_MEMBERS`).
pub(crate) mod sig_list {
    use serde::de::Error;
    use serde::ser::SerializeSeq;
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Sig;
    use crate::presence::PeerKey;

    pub fn serialize<S: Serializer>(v: &[(PeerKey, Sig)], s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(v.len()))?;
        for (k, sig) in v {
            seq.serialize_element(&(hex::encode(k), sig))?;
        }
        seq.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(PeerKey, Sig)>, D::Error> {
        let raw = Vec::<(String, Sig)>::deserialize(d)?;
        if raw.len() > super::MAX_MEMBERS {
            return Err(D::Error::custom("trop de signatures"));
        }
        raw.into_iter().map(|(k, sig)| Ok((super::decode_array::<32>(&k).map_err(D::Error::custom)?, sig))).collect()
    }
}
