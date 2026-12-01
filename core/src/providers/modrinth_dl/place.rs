//! Placement de l'objet dans le magasin et installation dans une instance.

use super::*;
use crate::store::index::{object_rel_path, StoreIndex};
use crate::store::link::{link_into, LinkKind};
use crate::types::{Error, Result};
use std::path::Path;

/// Rename atomique vers `object_rel_path(sha256)` + inscription dans l'index (sans alias).
pub(super) fn place_object(store_root: &Path, index: &StoreIndex, tmp: &Path, d: &Digests) -> Result<StoredObject> {
    let rel = object_rel_path(&d.sha256)?;
    let dest = store_root.join(&rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !dest.exists() {
        if let Err(e) = std::fs::rename(tmp, &dest) {
            if !dest.exists() {
                return Err(e.into());
            }
        }
    }
    index.insert(&d.sha256, &rel, d.size)?;
    Ok(StoredObject { sha256: d.sha256.clone(), rel_path: rel, size: d.size, from_cache: false })
}

// ---------- Installation ----------

pub(super) fn validate_filename(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == "."
        || name.contains("..")
        || name.contains(['/', '\\', ':', '\0'])
        || name.chars().any(|c| c.is_control());
    if bad {
        Err(Error::Invalid(format!("nom de fichier invalide : {name:?}")))
    } else {
        Ok(())
    }
}

/// Place l'objet dans `instance_game_dir/mods/<filename>` (hardlink, sinon copie) et incrémente
/// son compteur de références.
pub fn install_to_instance(
    object: &StoredObject,
    store_root: &Path,
    index: &StoreIndex,
    instance_game_dir: &Path,
    filename: &str,
) -> Result<LinkKind> {
    validate_filename(filename)?;
    let src = store_root.join(&object.rel_path);
    let kind = link_into(instance_game_dir, &format!("mods/{filename}"), &src)?;
    index.add_ref(&object.sha256)?;
    Ok(kind)
}
