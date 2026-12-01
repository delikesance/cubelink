//! Téléchargement dans le magasin des fichiers d'index à poser.

use super::*;

/// Télécharge dans le magasin (sans toucher à l'instance) les fichiers d'index à poser. Clé : chemin du fichier.
pub(in crate::modpack_update) async fn download_all(
    pack: &MrpackIndex,
    wanted: &[&Item],
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: &Option<FilesProgress>,
    cancel: &Arc<AtomicBool>,
) -> Result<(BTreeMap<String, StoredObject>, Vec<String>)> {
    let files: Vec<(&str, &MrpackFile)> = wanted
        .iter()
        .filter_map(|it| match it.source {
            Source::Index(i) => Some((it.path.as_str(), &pack.files[i])),
            Source::Over(_) => None,
        })
        .collect();
    let total = files.len() as u32;
    let dl = DlOptions { cancel: cancel.clone(), progress: None, ..opts.dl.clone() };
    let mut done = 0u32;
    let mut got = BTreeMap::new();
    // Fichiers « tolérants » (CurseForge) introuvables : la mise à jour continue, le joueur les pose lui-même.
    let mut missing = Vec::new();
    let mut results = stream::iter(files.iter().copied())
        .map(|(path, f)| {
            let dl = &dl;
            async move { (path, mrpack::fetch_file(f, store_root, index, dl).await) }
        })
        .buffer_unordered(opts.concurrency.max(1));
    while let Some((path, res)) = results.next().await {
        match res {
            Ok(obj) => {
                got.insert(path.to_string(), obj);
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) if pack.files.iter().any(|f| f.path == path && f.tolerant) => {
                tracing::warn!("mise à jour du modpack : fichier non récupéré ({path}) : {e}");
                missing.push(path.to_string());
            }
            Err(e) => return Err(e),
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
    missing.sort();
    Ok((got, missing))
}

/// Projets des fichiers du nouveau pack introuvables au téléchargement.
pub(in crate::modpack_update) fn missing_projects(new_state: &State, missing: &[String]) -> HashSet<Provenance> {
    new_state.items.values().filter(|it| missing.contains(&it.path)).filter_map(|it| it.provenance.clone()).collect()
}
