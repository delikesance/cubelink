//! Chiffrement du conteneur : dérivation de clé (Argon2id), scellement et ouverture (XChaCha20-Poly1305).

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::Payload;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::SigningKey;
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use super::{
    BackupError, BackupPayload, KdfParams, FORMAT_VERSION, HEADER_LEN, KDF_ARGON2ID, MAGIC, NONCE_LEN, SALT_LEN,
    TAG_LEN,
};

/// Normalise la phrase (NFKC : « é » composé ou décomposé donne la même clé) dans un tampon effacé à la chute.
pub(super) fn passphrase_bytes(p: &str) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(p.nfkc().collect::<String>().into_bytes())
}

pub(super) fn derive_key(pass: &[u8], salt: &[u8], p: KdfParams) -> Result<Zeroizing<[u8; 32]>, BackupError> {
    let params = Params::new(p.m_cost_kib, p.t_cost, p.parallelism, Some(32))
        .map_err(|e| BackupError::Invalid(format!("paramètres de dérivation invalides : {e}")))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(pass, salt, key.as_mut())
        .map_err(|e| BackupError::Invalid(format!("dérivation de la clé impossible : {e}")))?;
    Ok(key)
}

pub(super) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::Rng::fill_bytes(&mut rand::rand_core::UnwrapErr(rand::rngs::SysRng), &mut b);
    b
}

pub(super) fn cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(key.into())
}

pub(super) fn seal(payload: &[u8], passphrase: &str, params: KdfParams) -> Result<Vec<u8>, BackupError> {
    let salt = random_bytes::<SALT_LEN>();
    let nonce = random_bytes::<NONCE_LEN>();
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len() + TAG_LEN);
    out.extend_from_slice(MAGIC);
    out.push(FORMAT_VERSION);
    out.push(KDF_ARGON2ID);
    out.extend_from_slice(&params.m_cost_kib.to_le_bytes());
    out.extend_from_slice(&params.t_cost.to_le_bytes());
    out.extend_from_slice(&params.parallelism.to_le_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    debug_assert_eq!(out.len(), HEADER_LEN);
    let key = derive_key(&passphrase_bytes(passphrase), &salt, params)?;
    let ct = cipher(&key)
        .encrypt(&XNonce::from(nonce), Payload { msg: payload, aad: &out })
        .map_err(|_| BackupError::Invalid("chiffrement impossible".into()))?;
    out.extend_from_slice(&ct);
    Ok(out)
}

pub(super) fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Déchiffre une sauvegarde. Ne fait aucun calcul coûteux avant d'avoir vérifié magic, version et bornes.
pub fn decrypt_backup(bytes: &[u8], passphrase: &str) -> Result<BackupPayload, BackupError> {
    if bytes.len() < HEADER_LEN + TAG_LEN || &bytes[..4] != MAGIC {
        return Err(BackupError::NotABackup);
    }
    if bytes[4] != FORMAT_VERSION {
        return Err(BackupError::UnsupportedVersion(bytes[4]));
    }
    if bytes[5] != KDF_ARGON2ID {
        return Err(BackupError::UnsupportedVersion(bytes[5]));
    }
    let params = KdfParams { m_cost_kib: u32_at(bytes, 6), t_cost: u32_at(bytes, 10), parallelism: u32_at(bytes, 14) };
    if !params.within_bounds() {
        return Err(BackupError::BadPassphraseOrCorrupt);
    }
    let (header, ct) = bytes.split_at(HEADER_LEN);
    let salt = &header[18..18 + SALT_LEN];
    let nonce: [u8; NONCE_LEN] = header[18 + SALT_LEN..].try_into().map_err(|_| BackupError::NotABackup)?;
    // Des paramètres invalides pour Argon2 (ex. mémoire trop petite) ne peuvent venir que d'un fichier abîmé.
    let key =
        derive_key(&passphrase_bytes(passphrase), salt, params).map_err(|_| BackupError::BadPassphraseOrCorrupt)?;
    let plain = Zeroizing::new(
        cipher(&key)
            .decrypt(&XNonce::from(nonce), Payload { msg: ct, aad: header })
            .map_err(|_| BackupError::BadPassphraseOrCorrupt)?,
    );
    serde_json::from_slice::<BackupPayload>(&plain).map_err(|_| BackupError::BadPassphraseOrCorrupt)
}

pub(super) fn secret_of(payload: &BackupPayload) -> Result<Zeroizing<[u8; 32]>, BackupError> {
    let bad = || BackupError::Invalid("La clé de cette sauvegarde est illisible.".into());
    let raw = Zeroizing::new(hex::decode(&payload.identity_key).map_err(|_| bad())?);
    let arr: [u8; 32] = raw.as_slice().try_into().map_err(|_| bad())?;
    let secret = Zeroizing::new(arr);
    let public = hex::encode(SigningKey::from_bytes(&secret).verifying_key().to_bytes());
    if public != payload.public_key {
        return Err(BackupError::Invalid(
            "Cette sauvegarde est incohérente : la clé publique ne correspond pas.".into(),
        ));
    }
    Ok(secret)
}
