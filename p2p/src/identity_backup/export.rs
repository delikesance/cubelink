//! Export de l'identité : écriture atomique du fichier de sauvegarde chiffré.

use std::io::Write;
use std::path::Path;

use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use super::crypto::{random_bytes, seal};
use super::{io, BackupError, BackupPayload, KdfParams, MIN_PASSPHRASE_CHARS};
use crate::friends_db::FriendsDb;
use crate::identity::Identity;

/// Écrit `data` dans `dest` de façon atomique (temporaire puis renommage, remplace l'existant), droits 0600 sous unix.
pub(super) fn write_replace(dest: &Path, data: &[u8]) -> Result<(), BackupError> {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{}.tmp", hex::encode(random_bytes::<4>())));
    let tmp = dest.with_file_name(name);
    let res = (|| -> Result<(), BackupError> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(|e| io("création du fichier", e))?;
        f.write_all(data).map_err(|e| io("écriture du fichier", e))?;
        f.sync_all().map_err(|e| io("écriture du fichier", e))?;
        drop(f);
        std::fs::rename(&tmp, dest).map_err(|e| io("remplacement du fichier", e))
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Exporte l'identité et la liste d'amis dans `dest`, chiffrées par `passphrase`. Renvoie la clé publique (hex).
/// `scratch` : dossier privé pour la copie temporaire de la base.
pub fn export_identity(
    identity: &Identity,
    friends: &FriendsDb,
    scratch: &Path,
    passphrase: &str,
    dest: &Path,
) -> Result<String, BackupError> {
    export_identity_with(identity, friends, scratch, passphrase, dest, KdfParams::DEFAULT)
}

/// Comme [`export_identity`] avec un coût Argon2 choisi (tests : coût réduit).
#[doc(hidden)]
pub fn export_identity_with(
    identity: &Identity,
    friends: &FriendsDb,
    scratch: &Path,
    passphrase: &str,
    dest: &Path,
    params: KdfParams,
) -> Result<String, BackupError> {
    if passphrase.nfkc().count() < MIN_PASSPHRASE_CHARS {
        return Err(BackupError::WeakPassphrase);
    }
    if dest.is_dir() {
        return Err(BackupError::Invalid("Choisis un nom de fichier, pas un dossier.".into()));
    }
    let snapshot = friends.snapshot_bytes(scratch).map_err(|e| BackupError::Io(e.to_string()))?;
    let secret = Zeroizing::new(identity.secret_bytes());
    let public_key = identity.public_key_hex();
    let payload = BackupPayload {
        identity_key: hex::encode(secret.as_ref()),
        public_key: public_key.clone(),
        created_at: crate::util::now_secs(),
        friends_db: Some(data_encoding::BASE64.encode(&snapshot)),
    };
    let plain = Zeroizing::new(serde_json::to_vec(&payload).map_err(|e| BackupError::Invalid(e.to_string()))?);
    let sealed = seal(&plain, passphrase, params)?;
    write_replace(dest, &sealed)?;
    Ok(public_key)
}
