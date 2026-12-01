//! `apply` et `undo` : placer les fichiers et revenir à l'état d'origine.

use super::backup::{
    backup_root, move_to_backup, new_backup_id, prune_backups, restore_moved, valid_backup_id, write_manifest, Added,
    Manifest, Moved, Toggled,
};
use super::names::{invalid, loader_str};
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn do_install(
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    bdir: &Path,
    mf: &mut Manifest,
    pl: &Planned,
    obj: &StoredObject,
    replace: &[String],
) -> Result<()> {
    mods::validate_file_name(&pl.name)?;
    std::fs::create_dir_all(game_dir.join("mods"))?;
    let mut targets: Vec<String> = replace.to_vec();
    for n in [pl.name.clone(), format!("{}.disabled", pl.name)] {
        if !targets.contains(&n) {
            targets.push(n);
        }
    }
    let mut moved_now: Vec<Moved> = Vec::new();
    let rollback = |moved: &[Moved]| {
        for m in moved.iter().rev() {
            let _ = restore_moved(game_dir, bdir, m);
        }
    };
    for t in &targets {
        match move_to_backup(game_dir, bdir, t) {
            Ok(Some(m)) => moved_now.push(m),
            Ok(None) => {}
            Err(e) => {
                rollback(&moved_now);
                return Err(e);
            }
        }
    }
    if let Err(e) = link_into(game_dir, &format!("mods/{}", pl.name), &store_root.join(&obj.rel_path)) {
        rollback(&moved_now);
        return Err(e);
    }
    index.add_ref(&obj.sha256)?;
    mods::record_provenance(
        game_dir,
        &[(pl.name.clone(), Provenance { source: pl.source.as_str().into(), id: pl.project_id.clone() })],
    )?;
    mf.moved.extend(moved_now);
    mf.added.push(Added { file: pl.name.clone(), sha256: obj.sha256.clone() });
    Ok(())
}

/// Applique les actions choisies (ordre : activer / désactiver, puis installer / mettre à jour).
/// Une action en échec n'arrête pas les autres. Renvoie `backup_id = None` si rien n'a été modifié.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    prep: &PreparedFix,
    action_ids: &[String],
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    minecraft: &str,
    loader: Loader,
    progress: ProgressCb<'_>,
) -> Result<FixResult> {
    let chosen: Vec<&Step> = prep.steps.iter().filter(|s| action_ids.contains(&s.action.id)).collect();
    let ordered: Vec<&Step> = chosen
        .iter()
        .copied()
        .filter(|s| !matches!(s.op, Op::Install { .. }))
        .chain(chosen.iter().copied().filter(|s| matches!(s.op, Op::Install { .. })))
        .collect();
    let id = new_backup_id();
    let bdir = backup_root(game_dir).join(&id);
    let mut mf = Manifest { id: id.clone(), ..Default::default() };
    let (mut applied, mut failed) = (Vec::new(), Vec::new());
    let total = ordered.len() as u32;
    progress(0, total, "Application des correctifs");
    for (n, s) in ordered.iter().enumerate() {
        let r: Result<()> = match &s.op {
            Op::Enable(f) | Op::Disable(f) => {
                let enable = matches!(s.op, Op::Enable(_));
                mods::validate_file_name(f).and_then(|_| mods::toggle(game_dir, f, enable)).map(|_| {
                    mf.toggled.push(Toggled { file: f.clone(), was_enabled: !enable });
                })
            }
            Op::Install { pl, obj, replace } => {
                do_install(game_dir, store_root, index, &bdir, &mut mf, pl, obj, replace)
            }
        };
        match r {
            Ok(()) => applied.push(s.action.title.clone()),
            Err(e) => failed.push(FixFailure { title: s.action.title.clone(), error: e.to_string() }),
        }
        if !mf.is_empty() {
            let _ = write_manifest(&bdir, &mf);
        }
        progress(n as u32 + 1, total, &s.action.title);
    }
    let backup_id = if mf.is_empty() {
        let _ = std::fs::remove_dir_all(&bdir);
        None
    } else {
        write_manifest(&bdir, &mf)?;
        prune_backups(game_dir);
        Some(id)
    };
    let check = mod_check::check(game_dir, minecraft, loader_str(loader))?;
    Ok(FixResult { applied, failed, backup_id, check })
}

/// Annule une correction : retire les fichiers ajoutés, remet les fichiers déplacés, défait les activations.
pub fn undo(game_dir: &Path, backup_id: &str, index: &StoreIndex, minecraft: &str, loader: Loader) -> Result<ModCheck> {
    if !valid_backup_id(backup_id) {
        return Err(invalid("identifiant de sauvegarde invalide"));
    }
    let bdir = backup_root(game_dir).join(backup_id);
    let raw = std::fs::read(bdir.join("manifest.json"))
        .map_err(|_| Error::NotFound("sauvegarde introuvable (déjà annulée ou supprimée)".into()))?;
    let mf: Manifest = serde_json::from_slice(&raw).map_err(|e| invalid(format!("sauvegarde illisible : {e}")))?;
    let mut errors: Vec<String> = Vec::new();
    for a in mf.added.iter().rev() {
        match mods::remove(game_dir, &a.file) {
            Ok(()) => {
                let _ = index.release_ref(&a.sha256);
            }
            Err(Error::NotFound(_)) => {}
            Err(e) => errors.push(e.to_string()),
        }
    }
    for m in mf.moved.iter().rev() {
        if let Err(e) = restore_moved(game_dir, &bdir, m) {
            errors.push(format!("{} : {e}", m.file));
        }
    }
    for t in mf.toggled.iter().rev() {
        if let Err(e) = mods::toggle(game_dir, &t.file, t.was_enabled) {
            errors.push(format!("{} : {e}", t.file));
        }
    }
    if errors.is_empty() {
        let _ = std::fs::remove_dir_all(&bdir);
    } else {
        return Err(Error::Other(format!(
            "annulation incomplète ({}) ; la sauvegarde est conservée dans mods/{BACKUP_DIR}/{backup_id}",
            errors.join(" ; ")
        )));
    }
    mod_check::check(game_dir, minecraft, loader_str(loader))
}
