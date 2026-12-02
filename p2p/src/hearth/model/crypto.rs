//! Signature, signataire et séparation de domaine.

use std::fmt;

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::decode_array;
use crate::identity::Identity;
use crate::presence::PeerKey;

/// Signature ed25519 (64 octets), sérialisée en hexadécimal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sig(pub [u8; 64]);

impl fmt::Debug for Sig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sig({})", &hex::encode(self.0)[..16])
    }
}

impl Serialize for Sig {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(self.0))
    }
}

impl<'de> Deserialize<'de> for Sig {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let s = String::deserialize(d)?;
        decode_array::<64>(&s).map(Sig).map_err(D::Error::custom)
    }
}

// ---------------------------------------------------------------------------------------------------------
// Signature par domaine
// ---------------------------------------------------------------------------------------------------------

/// Ce qui sait signer pour Hearth : l'identité de l'utilisateur (et, pour les tests, une clé ed25519 brute).
pub trait HearthSigner {
    /// Clé publique de l'identité.
    fn peer_key(&self) -> PeerKey;
    /// Signature ed25519 brute du message.
    fn sign_raw(&self, msg: &[u8]) -> Sig;
}

impl HearthSigner for Identity {
    fn peer_key(&self) -> PeerKey {
        self.public_key().to_bytes()
    }
    fn sign_raw(&self, msg: &[u8]) -> Sig {
        Sig(self.sign(msg).to_bytes())
    }
}

impl HearthSigner for SigningKey {
    fn peer_key(&self) -> PeerKey {
        self.verifying_key().to_bytes()
    }
    fn sign_raw(&self, msg: &[u8]) -> Sig {
        Sig(self.sign(msg).to_bytes())
    }
}

pub(super) fn domain_message(domain: &[u8], body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(domain.len() + body.len());
    m.extend_from_slice(domain);
    m.extend_from_slice(body);
    m
}

/// Signe `domaine || corps`.
pub(crate) fn sign_domain(signer: &dyn HearthSigner, domain: &[u8], body: &[u8]) -> Sig {
    signer.sign_raw(&domain_message(domain, body))
}

/// Vérifie (ed25519 strict) la signature de `domaine || corps` par `key`. Une clé invalide donne `false`.
pub(crate) fn verify_domain(key: &PeerKey, domain: &[u8], body: &[u8], sig: &Sig) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(key) else { return false };
    vk.verify_strict(&domain_message(domain, body), &Signature::from_bytes(&sig.0)).is_ok()
}

/// Texte saisi : non vide après `trim`, borné, sans caractère de contrôle.
pub(crate) fn text_ok(s: &str, max_chars: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max_chars && !s.chars().any(char::is_control)
}

/// Chaîne hexadécimale de 64 caractères minuscules (SHA-256 ou BLAKE3).
pub(crate) fn is_hash_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}
