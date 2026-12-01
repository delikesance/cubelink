//! Création de l'instance importée et placement des fichiers.

use super::*;
use crate::instance::InstanceStore;
use crate::mrpack::{sanitize_name, FilesProgress};
use crate::store::index::{object_rel_path, StoreIndex};
use crate::store::link::{copy_into, link_into};
use crate::types::{Error, Instance, Result};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Paramètres d'un import.
#[derive(Clone)]
pub struct ImportParams {
    /// Nom choisi par le joueur ; sinon celui du lanceur d'origine.
    pub name: Option<String>,
    pub ram_mb: u32,
    pub max_bytes: u64,
}

impl Default for ImportParams {
    fn default() -> Self {
        Self { name: None, ram_mb: crate::instance::RAM_DEFAULT, max_bytes: DEFAULT_MAX_BYTES }
    }
}

/// Importe `det` : crée l'instance puis place les fichiers. Tout échec ou annulation supprime l'instance et relâche
/// les références prises dans le magasin. La source n'est jamais modifiée.
pub fn import_instance(
    det: &DetectedInstance,
    params: &ImportParams,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<Instance> {
    if let Some(why) = &det.unsupported {
        return Err(Error::Invalid(why.clone()));
    }
    let game = det.game_dir();
    let plan = plan_files(&game, params.max_bytes, &cancel)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let name = sanitize_name(params.name.as_deref().unwrap_or(&det.name));
    let instance = match instances.create(&name, &det.minecraft, det.loader.clone(), params.ram_mb) {
        Err(Error::Invalid(_)) => instances.create("Modpack", &det.minecraft, det.loader.clone(), params.ram_mb)?,
        other => other?,
    };
    let mut installed: Vec<String> = Vec::new();
    let res = place_files(&instance, &plan, instances, store_root, index, &progress, &cancel, &mut installed);
    match res {
        Ok(()) => instances.get(&instance.id),
        Err(e) => {
            for sha in &installed {
                let _ = index.release_ref(sha);
            }
            let _ = instances.delete(&instance.id);
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn place_files(
    instance: &Instance,
    plan: &[Planned],
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    progress: &Option<FilesProgress>,
    cancel: &AtomicBool,
    installed: &mut Vec<String>,
) -> Result<()> {
    let game_dir = instances.game_dir(&instance.id)?;
    let total = plan.len() as u32;
    let step = (total / 200).max(1);
    let mut bytes = 0u64;
    for (i, f) in plan.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        // Le fichier a pu être remplacé par un lien depuis le listage : on ne suit rien.
        match fs::symlink_metadata(&f.src) {
            Ok(m) if m.is_file() => {}
            // Disparu pendant la copie (l'autre lanceur tourne) : on passe.
            _ => continue,
        }
        if f.store {
            let (sha, _) = ingest(&f.src, store_root, index, cancel)?;
            let obj = store_root.join(object_rel_path(&sha)?);
            link_into(&game_dir, &f.rel, &obj)?;
            index.add_ref(&sha)?;
            installed.push(sha);
        } else {
            copy_into(&game_dir, &f.rel, &f.src)?;
        }
        bytes += f.size;
        let done = i as u32 + 1;
        if let Some(p) = progress {
            if done.is_multiple_of(step) {
                p(done, total);
            }
        }
    }
    if let Some(p) = progress {
        p(total, total);
    }
    tracing::info!("import d'instance : {} fichiers, {} octets", plan.len(), bytes);
    Ok(())
}
