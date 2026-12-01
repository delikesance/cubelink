//! Import, première étape : déchiffrement, validation et mise en attente jusqu'au prochain démarrage.

use std::path::Path;

use super::crypto::{decrypt_backup, secret_of};
use super::export::write_replace;
use super::{io, BackupError, DB_FILE, KEY_FILE, MAX_FILE_BYTES, PENDING_DIR, STAMP_FILE};
use crate::friends_db::FriendsDb;

pub(super) fn read_backup_file(path: &Path) -> Result<Vec<u8>, BackupError> {
    let meta = std::fs::metadata(path).map_err(|e| io("lecture du fichier", e))?;
    if !meta.is_file() {
        return Err(BackupError::NotABackup);
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(BackupError::NotABackup);
    }
    std::fs::read(path).map_err(|e| io("lecture du fichier", e))
}

/// Déchiffre et valide la sauvegarde `src`, puis la dépose dans `p2p_dir/import-pending/` pour le prochain démarrage.
/// Ne touche ni à l'identité ni à la base en cours. Renvoie la clé publique de l'identité à restaurer.
pub fn stage_import(p2p_dir: &Path, src: &Path, passphrase: &str) -> Result<String, BackupError> {
    let bytes = read_backup_file(src)?;
    let payload = decrypt_backup(&bytes, passphrase)?;
    let secret = secret_of(&payload)?;
    let db_bytes = match &payload.friends_db {
        Some(b64) => Some(
            data_encoding::BASE64
                .decode(b64.as_bytes())
                .map_err(|_| BackupError::Invalid("La liste d'amis de cette sauvegarde est illisible.".into()))?,
        ),
        None => None,
    };

    std::fs::create_dir_all(p2p_dir).map_err(|e| io("création du dossier", e))?;
    let tmp = p2p_dir.join(format!("{PENDING_DIR}.tmp"));
    let pending = p2p_dir.join(PENDING_DIR);
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| io("création du dossier", e))?;
    let res = (|| -> Result<(), BackupError> {
        if let Some(db) = &db_bytes {
            let db_path = tmp.join(DB_FILE);
            write_replace(&db_path, db)?;
            // La base doit s'ouvrir (schéma connu, pas de version plus récente) : sinon on refuse avant tout changement.
            let opened = FriendsDb::open(&db_path).map_err(|_| {
                BackupError::Invalid(
                    "La liste d'amis de cette sauvegarde est illisible ou vient d'une version plus récente.".into(),
                )
            })?;
            drop(opened);
            // Fermée proprement, la base n'a plus de journal WAL à côté.
            let _ = std::fs::remove_file(tmp.join("friends.db-wal"));
            let _ = std::fs::remove_file(tmp.join("friends.db-shm"));
        }
        write_replace(&tmp.join(KEY_FILE), secret.as_ref())?;
        write_replace(&tmp.join(STAMP_FILE), crate::util::now_secs().to_string().as_bytes())?;
        let _ = std::fs::remove_dir_all(&pending);
        std::fs::rename(&tmp, &pending).map_err(|e| io("dépôt de la restauration", e))
    })();
    if res.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    res?;
    Ok(payload.public_key.clone())
}

/// Une restauration est en attente de redémarrage.
pub fn has_pending_import(p2p_dir: &Path) -> bool {
    p2p_dir.join(PENDING_DIR).join(KEY_FILE).is_file()
}
