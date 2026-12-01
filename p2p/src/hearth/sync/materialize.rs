//! Écriture atomique d'un monde dans un dossier.

use std::path::Path;

use iroh_blobs::format::collection::Collection;
use iroh_blobs::Hash;
use rand::Rng;

use super::{check_names, io_err, SyncError, WorldStore};
use crate::hearth::version::BlobHash;

impl WorldStore {
    /// Écrit la collection dans `dest`, dossier **géré par Hearth** : il est remplacé en entier, de façon
    /// atomique (le monde est écrit dans un dossier voisin, puis échangé ; en cas d'échec l'ancien reste). Les
    /// fichiers sont des **copies** : jamais de lien dur vers le magasin, le jeu écrit dans les siens.
    pub async fn materialize(&self, collection: &BlobHash, dest: &Path) -> Result<usize, SyncError> {
        let root = Hash::from_bytes(*collection);
        let coll = Collection::load(root, self.store())
            .await
            .map_err(|e| SyncError::Invalid(format!("collection illisible : {e}")))?;
        let files = check_names(coll.iter().map(|(n, _)| n.as_str()))?;
        let parent = dest.parent().ok_or_else(|| SyncError::Invalid("dossier de destination sans parent".into()))?;
        std::fs::create_dir_all(parent).map_err(io_err(format!("création de {}", parent.display())))?;
        let base = dest
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| SyncError::Invalid("nom de destination invalide".into()))?
            .to_string();
        cleanup_stale(parent, &base);
        let nonce = format!("{:016x}", rand::rand_core::UnwrapErr(rand::rngs::SysRng).next_u64());
        let tmp = parent.join(format!("{base}.hearth-tmp-{nonce}"));
        let old = parent.join(format!("{base}.hearth-old-{nonce}"));
        std::fs::create_dir_all(&tmp).map_err(io_err(format!("création de {}", tmp.display())))?;
        let written = async {
            for (name, hash) in coll.iter() {
                let target = tmp.join(name);
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir).map_err(io_err(format!("création de {}", dir.display())))?;
                }
                self.store()
                    .blobs()
                    .export(*hash, &target)
                    .await
                    .map_err(|e| SyncError::Store(format!("export de {name} : {e}")))?;
            }
            Ok::<(), SyncError>(())
        }
        .await;
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        // Échange : l'ancien dossier est mis de côté, le neuf prend sa place ; sur échec on remet l'ancien.
        let had_old = dest.exists();
        if had_old {
            if let Err(e) = std::fs::rename(dest, &old) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(io_err(format!("remplacement de {}", dest.display()))(e));
            }
        }
        if let Err(e) = std::fs::rename(&tmp, dest) {
            if had_old {
                let _ = std::fs::rename(&old, dest);
            }
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(io_err(format!("remplacement de {}", dest.display()))(e));
        }
        if had_old {
            let _ = std::fs::remove_dir_all(&old);
        }
        Ok(files)
    }
}

/// Supprime les dossiers temporaires qu'un arrêt brutal a laissés à côté de `base`.
pub(super) fn cleanup_stale(parent: &Path, base: &str) {
    let (tmp, old) = (format!("{base}.hearth-tmp-"), format!("{base}.hearth-old-"));
    let Ok(rd) = std::fs::read_dir(parent) else { return };
    for e in rd.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(&tmp) || name.starts_with(&old) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}
