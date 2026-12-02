//! Installation d'un contenu dans une instance.

use super::*;
use crate::mod_fix;
use crate::mods::{self, Provenance};
use crate::providers::curseforge::MAX_FILE_BYTES;
use crate::providers::modrinth_api::{FileHashes, VersionFile};
use crate::providers::modrinth_dl::{fetch_into_store, fetch_into_store_unverified, DlOptions};
use crate::store::index::StoreIndex;
use crate::store::link::link_into;
use crate::types::{Instance, Loader, Result};
use std::collections::HashSet;
use std::path::Path;

/// État « installé » d'un pack de ressources ou d'un shader dans l'instance (fichiers encore présents, d'après la provenance).
/// Modpack et mod : résultat vide (les mods passent par `mod_fix::check_content`).
pub fn installed_check(game_dir: &Path, kind: BrowseKind, source: BrowseSource, id: &str) -> mod_fix::ContentCheck {
    let mut out = mod_fix::ContentCheck::default();
    if let Some((dir, _)) = kind.dir_and_ext().filter(|_| kind != BrowseKind::Mod) {
        out.installed = mods::files_of_project_in(game_dir, dir, source.as_str(), id)
            .into_iter()
            .filter(|f| game_dir.join(dir).join(f).is_file())
            .collect();
    }
    out
}

pub(crate) fn installed_project(game_dir: &Path, source: &str, id: &str) -> bool {
    let dir = game_dir.join("mods");
    mods::files_of_project(game_dir, source, id)
        .iter()
        .any(|f| dir.join(f).is_file() || dir.join(format!("{f}.disabled")).is_file())
}

// ---------- Téléchargement ----------

pub(crate) async fn fetch(
    pl: &Planned,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
) -> Result<crate::providers::modrinth_dl::StoredObject> {
    if pl.sha1.is_empty() && pl.sha512.is_empty() {
        return fetch_into_store_unverified(&pl.url, MAX_FILE_BYTES, store_root, index, dl).await;
    }
    let vf = VersionFile {
        url: pl.url.clone(),
        filename: pl.name.clone(),
        primary: true,
        size: pl.size,
        hashes: FileHashes { sha1: pl.sha1.clone(), sha512: pl.sha512.clone() },
    };
    fetch_into_store(&vf, store_root, index, dl).await
}

/// Installe un mod / resourcepack / shader (et les dépendances obligatoires des mods) dans l'instance.
#[allow(clippy::too_many_arguments)]
pub async fn install_content(
    p: &Providers,
    input: &BrowseInstallInput,
    inst: &Instance,
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    dl: &DlOptions,
    progress: ProgressCb<'_>,
) -> Result<InstallReport> {
    let (dir, ext) =
        input.kind.dir_and_ext().ok_or_else(|| invalid("un modpack s'installe dans une nouvelle instance"))?;
    let loader = Some(inst.loader.loader).filter(|l| *l != Loader::Vanilla);
    let mc = Some(inst.minecraft.as_str());
    let mut report = InstallReport::default();
    let (main, deps) = plan_main(p, input, mc, loader, ext).await?;
    if input.kind == BrowseKind::Mod {
        if let Some(pr) = mods::read_provenance(game_dir).get(&main.name) {
            if pr.source == "custom" {
                return Err(invalid(format!(
                    "un mod ajouté à la main porte déjà le nom {} : renomme-le ou supprime-le d'abord",
                    main.name
                )));
            }
        }
    }
    let mut files = vec![(main, false)];
    if input.kind == BrowseKind::Mod {
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(format!("{}:{}", input.source.as_str(), files[0].0.project_id));
        seen.insert(format!("{}:{}", input.source.as_str(), input.id));
        for d in plan_deps(p, deps, mc, loader, game_dir, &mut seen, &mut report.missing).await {
            if !files.iter().any(|(f, _)| f.name.eq_ignore_ascii_case(&d.name)) {
                files.push((d, true));
            }
        }
    }
    files.truncate(MAX_FILES);
    let total = files.len() as u32;
    progress(0, total, &files[0].0.name);
    // 1) tout télécharger (et vérifier) avant de modifier l'instance.
    let mut stored = Vec::with_capacity(files.len());
    for (i, (pl, _)) in files.iter().enumerate() {
        check_url(&pl.url, pl.source, p.allow_loopback)?;
        let o = fetch(pl, store_root, index, dl).await?;
        stored.push(o);
        progress(i as u32 + 1, total, &pl.name);
    }
    // 2) placer.
    let mods_dir = game_dir.join(dir);
    for ((pl, is_dep), obj) in files.iter().zip(&stored) {
        place_file(game_dir, store_root, index, inst, input, (dir, &mods_dir), (pl, *is_dep, obj), &mut report)?;
    }
    Ok(report)
}

/// Pose un fichier téléchargé dans l'instance (sauvegarde de l'ancienne version, liaison, provenance).
#[allow(clippy::too_many_arguments)]
fn place_file(
    game_dir: &Path,
    store_root: &Path,
    index: &StoreIndex,
    inst: &Instance,
    input: &BrowseInstallInput,
    (dir, mods_dir): (&str, &Path),
    (pl, is_dep, obj): (&Planned, bool, &crate::providers::modrinth_dl::StoredObject),
    report: &mut InstallReport,
) -> Result<()> {
    let exists = mods_dir.join(&pl.name).exists() || mods_dir.join(format!("{}.disabled", pl.name)).exists();
    if is_dep && exists {
        return Ok(()); // dépendance déjà présente (ex. issue d'un modpack) : on n'y touche pas
    }
    let mut backup = None;
    if input.kind == BrowseKind::Mod {
        // Le même mod sous un autre nom (modpack, ajout manuel, autre lanceur) : `remove_old_versions` ne le voit pas,
        // il serait resté à côté du nouveau jar (« Duplicate mod »). Même critère que `check_content`.
        let new_jar = store_root.join(&obj.rel_path);
        let disabled = format!("{}.disabled", pl.name);
        let prov = mods::read_provenance(game_dir);
        let mut same = mod_fix::same_mod_in_instance(
            game_dir,
            inst.loader.loader,
            &new_jar,
            &[pl.name.as_str(), disabled.as_str()],
        )?;
        // Même projet (même provenance) : déjà géré, sans sauvegarde, par `remove_old_versions`.
        same.retain(|f| {
            !prov
                .get(f.strip_suffix(".disabled").unwrap_or(f))
                .is_some_and(|p| p.source == pl.source.as_str() && p.id == pl.project_id)
        });
        // Une dépendance désactivée (`.jar.disabled`) ne la fournit pas : on ne saute que si un jar activé la porte.
        if is_dep && same.iter().any(|f| !f.ends_with(".disabled")) {
            return Ok(()); // dépendance déjà fournie sous un autre nom : pas de doublon
        }
        backup = mod_fix::backup_replaced(game_dir, &same)?;
        let r = mods::remove_old_versions(game_dir, pl.source.as_str(), &pl.project_id, std::slice::from_ref(&pl.name));
        if let Err(e) = r {
            if let Some(b) = backup.take() {
                b.rollback(game_dir);
            }
            return Err(e);
        }
        let _ = std::fs::remove_file(mods_dir.join(format!("{}.disabled", pl.name)));
    }
    if let Err(e) = link_into(game_dir, &format!("{dir}/{}", pl.name), &store_root.join(&obj.rel_path)) {
        if let Some(b) = backup.take() {
            b.rollback(game_dir);
        }
        return Err(e);
    }
    index.add_ref(&obj.sha256)?;
    if input.kind != BrowseKind::Mod {
        // Pack de ressources / shader : l'ancienne version du même projet part, une fois la nouvelle posée
        // (un échec de liaison laisse l'ancienne en place ; pas de sauvegarde : il se retélécharge).
        mods::remove_old_versions_in(
            game_dir,
            dir,
            pl.source.as_str(),
            &pl.project_id,
            std::slice::from_ref(&pl.name),
        )?;
    }
    let recorded = mods::record_provenance(
        game_dir,
        &[(
            mods::provenance_key(dir, &pl.name),
            Provenance { source: pl.source.as_str().into(), id: pl.project_id.clone() },
        )],
    );
    // Le jar est posé : on consigne la sauvegarde même si la provenance n'a pas pu être écrite (`undo` retire le jar posé).
    if let Some(b) = backup {
        report.replaced.extend(b.files());
        b.commit(game_dir, &pl.name, &obj.sha256);
    }
    recorded?;
    report.installed.push(pl.name.clone());
    Ok(())
}
