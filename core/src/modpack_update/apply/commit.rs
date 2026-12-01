//! Application de la mise à jour : téléchargement hors instance, manifeste de l'opération, pose des fichiers, remise en état.

use super::*;

/// Fichiers du nouveau pack à poser (ajoutés ou remplacés).
pub(super) fn wanted_items(plan: &Plan) -> Vec<&Item> {
    plan.actions
        .iter()
        .filter_map(|a| match a {
            Action::Add { item, .. } | Action::Replace { item, .. } => Some(item),
            Action::Remove { .. } => None,
        })
        .collect()
}

/// Phase A : extrait les overrides voulus et télécharge les fichiers d'index, hors de l'instance. Un échec ici ne
/// change rien : le dossier de sauvegarde `bdir` est retiré.
#[allow(clippy::too_many_arguments)]
pub(super) async fn stage_and_download(
    wanted: &[&Item],
    new_idx: &MrpackIndex,
    new_zip: &mut ZipArchive<std::fs::File>,
    new_over: &[OverrideEntry],
    bdir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: &Option<FilesProgress>,
    cancel: &Arc<AtomicBool>,
) -> Result<(BTreeMap<String, StoredObject>, Vec<String>)> {
    let staged = (|| -> Result<()> {
        let subset: Vec<OverrideEntry> = wanted
            .iter()
            .filter_map(|it| match it.source {
                Source::Over(i) => Some(OverrideEntry { index: new_over[i].index, rel: new_over[i].rel.clone() }),
                Source::Index(_) => None,
            })
            .collect();
        if !subset.is_empty() {
            mrpack::extract_overrides(new_zip, &subset, &bdir.join("staged"), opts, cancel)?;
        }
        Ok(())
    })();
    let objects = match staged {
        Ok(()) => download_all(new_idx, wanted, store_root, index, opts, progress, cancel).await,
        Err(e) => Err(e),
    };
    objects.inspect_err(|_| {
        let _ = std::fs::remove_dir_all(bdir);
    })
}

/// Manifeste de l'opération, écrit avant le premier déplacement : fichiers déplacés et fichiers posés.
pub(super) fn build_record(
    id: &str,
    inst: &Instance,
    new_origin: &PackOrigin,
    new_loader: &LoaderSpec,
    plan: &Plan,
    objects: &BTreeMap<String, StoredObject>,
    disk_prov: &BTreeMap<String, Provenance>,
) -> Manifest {
    let mut mf = Manifest {
        id: id.to_string(),
        from: inst.pack.clone(),
        to: new_origin.clone(),
        loader_from: inst.loader.clone(),
        loader_to: new_loader.clone(),
        moved: Vec::new(),
        added: Vec::new(),
    };
    for a in &plan.actions {
        match a {
            Action::Remove { old } | Action::Replace { old, .. } => mf.moved.push(Moved {
                rel: old.actual.clone(),
                provenance: jar_key(&old.actual).and_then(|k| disk_prov.get(&k).cloned()),
            }),
            Action::Add { .. } => {}
        }
        match a {
            Action::Add { item, dest } | Action::Replace { item, dest, .. } => {
                mf.added.push(Added {
                    rel: dest.clone(),
                    // Sans empreinte de référence (CurseForge), celle de l'objet posé : l'annulation doit le reconnaître.
                    digest: match objects.get(&item.path) {
                        Some(o) if item.digest.hex.is_empty() => {
                            Digest { alg: Alg::Sha256, hex: o.sha256.to_ascii_lowercase() }
                        }
                        _ => item.digest.clone(),
                    },
                    sha256: objects.get(&item.path).map(|o| o.sha256.clone()),
                    prov_key: jar_key(dest).filter(|_| item.provenance.is_some()),
                })
            }
            Action::Remove { .. } => {}
        }
    }
    mf
}

/// Remet l'instance en état après un échec (ce qui n'a pas été posé est toléré) et rend l'erreur d'origine.
pub(super) fn abort_update(game_dir: &Path, bdir: &Path, mf: &Manifest, index: &StoreIndex, e: Error) -> Error {
    let (errors, _) = revert(game_dir, bdir, mf, index, true);
    if errors.is_empty() {
        let _ = std::fs::remove_dir_all(bdir);
    } else {
        tracing::warn!(
            "mise à jour du modpack : remise en état incomplète ({}) ; sauvegarde conservée : {}",
            errors.join(" ; "),
            bdir.display()
        );
    }
    e
}

/// Phase B : déplace les fichiers retirés ou remplacés dans la sauvegarde, pose les nouveaux, met à jour la provenance
/// et l'origine du pack.
#[allow(clippy::too_many_arguments)]
pub(super) fn place_update(
    instances: &InstanceStore,
    inst: &Instance,
    new_origin: &PackOrigin,
    new_loader: &LoaderSpec,
    (mf, plan, objects): (&Manifest, &Plan, &BTreeMap<String, StoredObject>),
    (game_dir, bdir, store_root): (&Path, &Path, &Path),
    index: &StoreIndex,
) -> Result<()> {
    for m in &mf.moved {
        let src = disk_path(game_dir, &m.rel);
        let dst = bdir.join("files").join(m.rel.split('/').collect::<PathBuf>());
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&src, &dst)?;
    }
    let forget: Vec<String> = mf.moved.iter().filter_map(|m| jar_key(&m.rel)).collect();
    mods::forget_provenance(game_dir, &forget)?;
    let mut record: Vec<(String, Provenance)> = Vec::new();
    for a in &plan.actions {
        let (Action::Add { item, dest } | Action::Replace { item, dest, .. }) = a else {
            continue;
        };
        match item.source {
            Source::Index(_) => {
                let obj = objects
                    .get(&item.path)
                    .ok_or_else(|| Error::Other(format!("{} : fichier non téléchargé", item.path)))?;
                link_into(game_dir, dest, &store_root.join(&obj.rel_path))?;
                index.add_ref(&obj.sha256)?;
            }
            Source::Over(_) => {
                let from = bdir.join("staged").join(item.path.split('/').collect::<PathBuf>());
                let to = disk_path(game_dir, dest);
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&from, &to)?;
            }
        }
        if let (Some(k), Some(p)) = (jar_key(dest), &item.provenance) {
            record.push((k, p.clone()));
        }
    }
    mods::record_provenance(game_dir, &record)?;
    let _ = std::fs::remove_dir_all(bdir.join("staged"));
    instances.set_pack(&inst.id, Some(new_origin.clone()))?;
    if *new_loader != inst.loader {
        instances.set_loader(&inst.id, new_loader.clone())?;
    }
    Ok(())
}
