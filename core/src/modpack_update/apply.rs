//! Application d'une mise à jour (téléchargement, puis modification de l'instance).

use super::*;

// Point d'entrée de l'import (`mrpack.rs`) : `mod record` est privé, ce glob (`pub use apply::*`) les rend publics.
pub use super::record::{stamp_origin, RECORD_FILE};
pub(crate) use super::record::{write_install_record, PlacedFile};

/// Applique la mise à jour vers `new_pack` (`.mrpack` ou zip CurseForge) sur l'instance `instance_id`.
///
/// Ancien état : le relevé de l'instance s'il est valable ([`needs_old_pack`] vaut alors `false`), sinon `old_pack`
/// (la version installée, retéléchargée par l'appelant). `new_origin` : projet et version de `new_pack` (enregistrés
/// dans `Instance.pack` en dernier). `cf` : résolution des fichiers CurseForge.
/// Les futurs de ce module lisent et écrivent le disque de façon synchrone : l'appelant l'exécute hors du fil
/// principal de l'interface (`spawn_blocking`).
#[allow(clippy::too_many_arguments)]
pub async fn apply(
    instances: &InstanceStore,
    instance_id: &str,
    old_pack: Option<&Path>,
    new_pack: &Path,
    new_origin: PackOrigin,
    cf: &CfResolver,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<ModpackUpdateResult> {
    let inst = instances.get(instance_id)?;
    let game_dir = instances.game_dir(instance_id)?;
    let recorded = record::old_state(&game_dir, &inst);
    let prepared = match mrpack::detect(new_pack)? {
        mrpack::PackKind::Modrinth => prepare_modrinth(&inst, recorded, old_pack, new_pack, &new_origin, opts)?,
        mrpack::PackKind::CurseForge => {
            let prepared =
                curseforge::prepare(&inst, recorded, old_pack, new_pack, &new_origin, cf, opts, &cancel).await?;
            curseforge::refuse_duplicates(&prepared, &game_dir)?;
            prepared
        }
        mrpack::PackKind::Plain => return Err(invalid("format de modpack inconnu")),
    };
    apply_prepared(instances, &inst, prepared, new_origin, store_root, index, opts, &progress, &cancel).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn apply_prepared(
    instances: &InstanceStore,
    inst: &Instance,
    prepared: Prepared,
    new_origin: PackOrigin,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: &Option<FilesProgress>,
    cancel: &Arc<AtomicBool>,
) -> Result<ModpackUpdateResult> {
    let Prepared { old_state, new_state, new_idx, mut new_zip, new_over, opts: own_opts, unresolved } = prepared;
    let opts = own_opts.as_ref().unwrap_or(opts);
    let (old_state, new_state, new_idx, new_zip, new_over) =
        (&old_state, &new_state, &new_idx, &mut new_zip, &new_over[..]);
    let game_dir = instances.game_dir(&inst.id)?;
    let disk_prov = mods::read_provenance(&game_dir);
    let mut plan = plan(old_state, new_state, &game_dir)?;

    let id = new_backup_id();
    let bdir = backup_root(&game_dir).join(&id);
    let wanted = wanted_items(&plan);
    // Phase A : tout ce qui est nécessaire est téléchargé et extrait hors de l'instance. Un échec ici ne change rien.
    let (objects, missing) =
        stage_and_download(&wanted, new_idx, new_zip, new_over, &bdir, store_root, index, opts, progress, cancel)
            .await?;

    // Un fichier introuvable n'est ni ajouté ni remplacé : l'ancien reste en place, le joueur pose le nouveau.
    // De même, l'ancienne version d'un mod dont la nouvelle est introuvable (autre nom de fichier, même projet) reste :
    // sinon le joueur n'aurait plus du tout ce mod.
    let mut missing_projects = missing_projects(new_state, &missing);
    missing_projects.extend(unresolved.iter().map(|(_, p)| p.clone()));
    plan.actions.retain(|a| match a {
        Action::Add { item, .. } | Action::Replace { item, .. } => !missing.contains(&item.path),
        Action::Remove { old } => !old.project.as_ref().is_some_and(|p| missing_projects.contains(p)),
    });
    // Un jar du pack dont le modid est déjà porté par un jar du joueur (même mod pris sur l'autre source) n'est pas posé.
    let staged_dir = bdir.join("staged");
    duplicates::drop_player_duplicates(&mut plan, &game_dir, old_state, new_state, |item| match item.source {
        Source::Index(_) => objects.get(&item.path).map(|o| store_root.join(&o.rel_path)),
        Source::Over(_) => Some(staged_dir.join(item.path.split('/').collect::<PathBuf>())),
    });
    let (added, removed, replaced) = plan.counts();

    // Phase B : modification de l'instance, manifeste écrit avant le premier déplacement.
    let new_loader = LoaderSpec { loader: new_idx.loader.loader, version: new_idx.loader.version.clone() };
    let mf = build_record(&id, inst, &new_origin, &new_loader, &plan, &objects, &disk_prov);
    if let Err(e) = write_manifest(&bdir, &mf).and_then(|()| record::save_to_backup(&game_dir, &bdir)) {
        return Err(abort_update(&game_dir, &bdir, &mf, index, e));
    }
    let placed = place_update(
        instances,
        inst,
        &new_origin,
        &new_loader,
        (&mf, &plan, &objects),
        (&game_dir, &bdir, store_root),
        index,
    );
    if let Err(e) = placed {
        // Ce qui n'a pas été posé n'existe pas encore : `revert` tolère une opération inachevée.
        let _ = instances.set_pack(&inst.id, inst.pack.clone());
        let _ = instances.set_loader(&inst.id, inst.loader.clone());
        return Err(abort_update(&game_dir, &bdir, &mf, index, e));
    }
    // La mise à jour est faite : un relevé non réécrit n'est pas fatal (l'ancien, d'une autre origine, sera ignoré et
    // la prochaine mise à jour retéléchargera l'ancien pack).
    if let Err(e) =
        record::write_state(&game_dir, &new_origin, new_state, old_state, &objects, &missing, &missing_projects)
    {
        tracing::warn!("relevé du modpack non réécrit après la mise à jour : {e}");
    }
    prune_backups(&game_dir);
    let mut missing = missing;
    missing.extend(unresolved.into_iter().map(|(label, _)| label));
    Ok(ModpackUpdateResult { added, removed, replaced, kept: plan.kept, missing, backup_id: id })
}

mod commit;
mod download;
mod prepare;

use commit::*;
pub(in crate::modpack_update) use download::*;
pub(in crate::modpack_update) use prepare::*;
