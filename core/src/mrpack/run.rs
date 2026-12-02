//! Téléchargement des fichiers du pack et déroulé de l'import avec rollback.

use super::*;
use crate::instance::InstanceStore;
use crate::mods::{self, Provenance};
use crate::providers::curseforge::MAX_FILE_BYTES;
use crate::providers::modrinth_api::{FileHashes, VersionFile};
use crate::providers::modrinth_dl::{fetch_into_store, fetch_into_store_unverified, DlOptions, StoredObject};
use crate::store::index::StoreIndex;
use crate::store::link::link_into;
use crate::types::{Error, Instance, Result};
use futures_util::stream::{self, StreamExt};
use std::collections::HashSet;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use zip::ZipArchive;

pub(super) fn with_file_ctx(path: &str, e: Error) -> Error {
    match e {
        Error::Integrity { expected, actual } => Error::Integrity { expected: format!("{path} : {expected}"), actual },
        Error::Network(m) => Error::Network(format!("{path} : {m}")),
        Error::Invalid(m) => Error::Invalid(format!("{path} : {m}")),
        Error::NotFound(m) => Error::NotFound(format!("{path} : {m}")),
        Error::Io(e) => Error::Other(format!("{path} : {e}")),
        Error::Other(m) => Error::Other(format!("{path} : {m}")),
        other => other,
    }
}

pub(crate) async fn fetch_file(
    file: &MrpackFile,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
) -> Result<StoredObject> {
    if file.unverified {
        let Some(url) = file.downloads.first() else {
            return Err(with_file_ctx(&file.path, Error::Network("aucune URL".into())));
        };
        return fetch_into_store_unverified(url, MAX_FILE_BYTES, store_root, index, dl)
            .await
            .map_err(|e| with_file_ctx(&file.path, e));
    }
    let filename = file.path.rsplit('/').next().unwrap_or(&file.path).to_string();
    let mut last = Error::Network("aucune URL".into());
    for url in &file.downloads {
        let vf = VersionFile {
            url: url.clone(),
            filename: filename.clone(),
            primary: true,
            size: file.file_size,
            hashes: FileHashes { sha1: file.sha1.clone(), sha512: file.sha512.clone() },
        };
        match fetch_into_store(&vf, store_root, index, dl).await {
            Ok(o) => return Ok(o),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => last = e,
        }
    }
    Err(with_file_ctx(&file.path, last))
}

/// Importe un `.mrpack` : crée l'instance, télécharge et installe les fichiers, extrait les overrides.
#[allow(clippy::too_many_arguments)]
pub async fn import(
    zip_path: &Path,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<Instance> {
    let mut archive = open_zip(zip_path)?;
    let bytes = read_index_json(&mut archive)?;
    let pack = parse_index_bytes(&bytes)?;
    for f in &pack.files {
        for u in &f.downloads {
            check_url(u, opts)?;
        }
    }
    import_pack(pack, archive, &Layout::mrpack(), instances, store_root, index, opts, progress, cancel)
        .await
        .map(|(i, _)| i)
}

/// Crée l'instance décrite par `pack`, installe ses fichiers puis extrait les overrides de `layout`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn import_pack(
    pack: MrpackIndex,
    mut archive: ZipArchive<File>,
    layout: &Layout,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<(Instance, Vec<String>)> {
    let plan = plan_overrides(&mut archive, opts, layout)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }

    let name = sanitize_name(&pack.name);
    let instance = match instances.create(&name, &pack.minecraft, pack.loader.clone(), opts.ram_mb) {
        Err(Error::Invalid(_)) => instances.create("Modpack", &pack.minecraft, pack.loader.clone(), opts.ram_mb)?,
        other => other?,
    };
    let mut installed: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let res = run_import(
        &instance,
        &pack,
        &mut archive,
        &plan,
        instances,
        store_root,
        index,
        opts,
        &progress,
        &cancel,
        &mut installed,
        &mut missing,
    )
    .await;
    match res {
        Ok(()) => instances.get(&instance.id).map(|i| (i, missing)),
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
pub(super) async fn run_import(
    instance: &Instance,
    pack: &MrpackIndex,
    archive: &mut ZipArchive<File>,
    plan: &[OverrideEntry],
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: &Option<FilesProgress>,
    cancel: &Arc<AtomicBool>,
    installed: &mut Vec<String>,
    missing: &mut Vec<String>,
) -> Result<()> {
    let game_dir = instances.game_dir(&instance.id)?;
    let dl = DlOptions { cancel: cancel.clone(), progress: None, ..opts.dl.clone() };
    // Un fichier sans hash déjà fourni par les overrides au même chemin n'est pas retéléchargé.
    let in_overrides: HashSet<String> = plan.iter().map(|o| o.rel.to_ascii_lowercase()).collect();
    let files: Vec<&MrpackFile> = pack
        .files
        .iter()
        .filter(|f| !f.client_unsupported() && !(f.tolerant && in_overrides.contains(&f.path.to_ascii_lowercase())))
        .collect();
    let total = files.len() as u32;
    let mut done = 0u32;
    // Provenance des jars posés, écrite en une fois après la boucle (l'ordre d'arrivée est aléatoire).
    let mut provenance: Vec<(String, Provenance)> = Vec::new();
    // Fichiers d'index effectivement posés (pas les manquants), avec leur objet du magasin : relevé de l'installation.
    let mut placed: Vec<(&MrpackFile, String)> = Vec::new();
    // Fichiers tolérants non récupérés : le relevé garde leur empreinte attendue (le joueur les posera).
    let mut expected_missing: Vec<&MrpackFile> = Vec::new();
    let mut results = stream::iter(files.iter().copied())
        .map(|f| {
            let dl = &dl;
            async move { (f, fetch_file(f, store_root, index, dl).await) }
        })
        .buffer_unordered(opts.concurrency.max(1));
    while let Some((f, res)) = results.next().await {
        let obj = match res {
            Ok(o) => o,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) if f.tolerant => {
                expected_missing.push(f);
                tracing::warn!("mod CurseForge non récupéré ({}) : {e}", f.path);
                missing.push(f.path.rsplit('/').next().unwrap_or(&f.path).to_string());
                done += 1;
                if let Some(p) = progress {
                    p(done, total);
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        let src = store_root.join(&obj.rel_path);
        link_into(&game_dir, &f.path, &src).map_err(|e| with_file_ctx(&f.path, e))?;
        index.add_ref(&obj.sha256)?;
        placed.push((f, obj.sha256.clone()));
        installed.push(obj.sha256);
        if let (Some(name), Some(p)) = (mod_jar_name(&f.path), &f.provenance) {
            provenance.push((name.to_string(), p.clone()));
        }
        done += 1;
        if let Some(p) = progress {
            p(done, total);
        }
    }
    drop(results);
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    extract_overrides(archive, plan, &game_dir, opts, cancel)?;
    // Un override qui remplace un jar du pack en change le contenu : on n'en garde pas la provenance.
    provenance.retain(|(name, _)| !in_overrides.contains(&format!("mods/{name}").to_ascii_lowercase()));
    // Sans cette provenance, les dépendances du catalogue, les mises à jour et `remove_old_versions` ignorent ces mods.
    mods::record_provenance(&game_dir, &provenance)?;
    // Sans relevé, une mise à jour retélécharge l'ancien pack : ce n'est donc pas fatal pour l'import.
    let placed: Vec<crate::modpack_update::PlacedFile<'_>> =
        placed.iter().map(|(file, sha256)| crate::modpack_update::PlacedFile { file, sha256 }).collect();
    if let Err(e) = crate::modpack_update::write_install_record(&game_dir, &placed, &expected_missing, archive, plan) {
        tracing::warn!("relevé du modpack non écrit : {e}");
    }
    Ok(())
}

// ---------- CurseForge et zip générique ----------
