//! Mise à jour du modpack d'une instance : relevé, application, annulation.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use core_lib::browse::{BrowseInstallInput, BrowseKind, BrowseSource};
use core_lib::modpack_update::{ModpackUpdate, ModpackUpdateResult};
use core_lib::providers::modrinth_dl::DlOptions;
use core_lib::types::Instance;
use core_lib::{browse, modpack_update};

use super::providers::{cf_resolver, providers};
use super::search::{pack_loader, uuid_like, valid_version_id};
use crate::error::user_msg;
use crate::install::{ensure_game, Progress};
use crate::state::{lock, AppState};

/// Mises à jour de modpack en cours (une seule à la fois par instance).
pub(super) fn pack_updates_busy() -> &'static Mutex<HashSet<String>> {
    pub(super) static BUSY: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    BUSY.get_or_init(Default::default)
}

/// Une mise à jour ou une annulation de modpack modifie cette instance : le jeu ne doit pas démarrer dessus.
pub(crate) fn pack_update_running(instance_id: &str) -> bool {
    lock(pack_updates_busy()).contains(instance_id)
}

/// Libère l'instance à la fin de l'opération, même en cas d'échec.
pub(super) struct PackUpdateGuard(String);

impl PackUpdateGuard {
    pub(super) fn take(instance_id: &str) -> Result<Self, String> {
        if !lock(pack_updates_busy()).insert(instance_id.to_string()) {
            return Err("une mise à jour de ce modpack est déjà en cours".into());
        }
        Ok(Self(instance_id.to_string()))
    }
}

impl Drop for PackUpdateGuard {
    fn drop(&mut self) {
        lock(pack_updates_busy()).remove(&self.0);
    }
}

/// Résultat de la dernière détection par instance : (version installée au moment du calcul, instant, résultat).
/// Évite de questionner Modrinth à chaque ouverture de l'instance.
pub(super) const UPDATE_CHECK_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

pub(super) type UpdateCache = Mutex<HashMap<String, (String, std::time::Instant, Option<ModpackUpdate>)>>;

pub(super) fn update_cache() -> &'static UpdateCache {
    pub(super) static CACHE: OnceLock<UpdateCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Sources dont la mise à jour de modpack est prise en charge.
pub(super) fn is_updatable_source(source: &str) -> bool {
    matches!(source, "modrinth" | "curseforge")
}

impl AppState {
    /// Mise à jour disponible pour le modpack installé (Modrinth ou CurseForge), `None` si l'instance est à jour ou sans origine connue.
    /// Mise en cache 30 minutes ; une erreur réseau est renvoyée (l'interface l'ignore) et n'est pas mise en cache.
    pub async fn modpack_update_check(&self, instance_id: &str) -> Result<Option<ModpackUpdate>, String> {
        let (inst, _) = self.instance_game_dir(instance_id)?;
        let Some(pack) = inst.pack.clone().filter(|o| is_updatable_source(&o.source)) else { return Ok(None) };
        if let Some((v, at, r)) = lock(update_cache()).get(instance_id) {
            if *v == pack.version_id && at.elapsed() < UPDATE_CHECK_TTL {
                return Ok(r.clone());
            }
        }
        let r = modpack_update::check(&providers(), &inst).await.map_err(|e| user_msg(&e))?;
        lock(update_cache()).insert(instance_id.to_string(), (pack.version_id, std::time::Instant::now(), r.clone()));
        Ok(r)
    }

    /// Passe le modpack à la version `version_id` : ne touche que les fichiers du pack, garde ceux du joueur,
    /// sauvegarde l'ancien état (annulable avec `modpack_update_undo`).
    pub async fn modpack_update_apply(
        &self,
        instance_id: &str,
        version_id: &str,
    ) -> Result<ModpackUpdateResult, String> {
        let (inst, _) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        let Some(pack) = inst.pack.clone().filter(|o| is_updatable_source(&o.source)) else {
            return Err(
                "Cette instance n'a pas d'origine de modpack connue : la mise à jour n'est pas possible.".into()
            );
        };
        if !valid_version_id(&pack.source, version_id) {
            return Err("identifiant de version invalide".into());
        }
        if version_id == pack.version_id {
            return Err("Cette version du modpack est déjà installée.".into());
        }
        let _guard = PackUpdateGuard::take(instance_id)?;
        let tmp = self.paths.root.join("tmp").join(format!("modpack-update-{}", uuid_like()));
        let res = self.modpack_update_run(&inst, &pack, version_id, &tmp).await;
        let _ = std::fs::remove_dir_all(&tmp);
        lock(update_cache()).remove(instance_id);
        res
    }

    pub(super) async fn modpack_update_run(
        &self,
        inst: &Instance,
        pack: &core_lib::types::PackOrigin,
        version_id: &str,
        tmp: &Path,
    ) -> Result<ModpackUpdateResult, String> {
        let p = providers();
        let dl = DlOptions::default();
        let cb = |d: u32, t: u32, l: &str| self.emit_browse_progress(d, t, l);
        let source = if pack.source == "curseforge" { BrowseSource::Curseforge } else { BrowseSource::Modrinth };
        let input = |v: &str| BrowseInstallInput {
            source,
            id: pack.project_id.clone(),
            kind: BrowseKind::Modpack,
            version_id: Some(v.to_string()),
            instance_id: None,
            ram_mb: None,
        };
        // L'ancien pack n'est retéléchargé que si l'instance n'a pas de relevé de ses fichiers.
        let old_file = if modpack_update::needs_old_pack(&self.instances, &inst.id).map_err(|e| user_msg(&e))? {
            let (file, _) = browse::fetch_modpack(&p, &input(&pack.version_id), &self.paths.store, &self.store, &tmp.join("old"), &dl, &cb)
                .await
                .map_err(|e| format!("Impossible de récupérer la version installée du modpack pour la comparer ({}). La mise à jour n'a pas été appliquée.", user_msg(&e)))?;
            Some(file)
        } else {
            None
        };
        let (new_file, new_origin) =
            browse::fetch_modpack(&p, &input(version_id), &self.paths.store, &self.store, &tmp.join("new"), &dl, &cb)
                .await
                .map_err(|e| user_msg(&e))?;

        // Le loader change de version (même Minecraft, même loader) : il doit être installable AVANT de toucher à l'instance.
        let new_loader = {
            let f = new_file.clone();
            tokio::task::spawn_blocking(move || pack_loader(&f))
                .await
                .map_err(|_| "mise à jour interrompue".to_string())?
                .map_err(|e| user_msg(&e))?
        };
        if new_loader.loader == inst.loader.loader && new_loader != inst.loader {
            let probe = Instance { loader: new_loader, ..inst.clone() };
            let noop: Progress = Arc::new(|_| {});
            let java_setting =
                crate::install::JavaSetting::for_instance(probe.java_path.as_deref(), self.settings_get().java_path);
            ensure_game(&self.paths, &probe, java_setting, noop).await.map_err(|e| user_msg(&e))?;
        }

        // Les téléchargements ont pu durer : le jeu n'a pas le droit d'avoir démarré entre-temps.
        self.ensure_not_running(&inst.id)?;
        let mut opts = core_lib::mrpack::ImportOptions::default();
        if crate::test_hooks::hooks().test_mode {
            opts.allowed_hosts.extend(["127.0.0.1".to_string(), "localhost".to_string()]);
            opts.allow_http = true;
        }
        let cf = cf_resolver();
        let emit = self.emit.clone();
        let progress: core_lib::mrpack::FilesProgress = Arc::new(move |d, t| {
            emit("browse://progress", serde_json::json!({ "done": d, "total": t, "label": "Mise à jour du modpack" }))
        });
        let (instances, store, store_root, id) =
            (self.instances.clone(), self.store.clone(), self.paths.store.clone(), inst.id.clone());
        // Les futurs d'import ne sont pas prouvés `Send` par rustc : on les exécute sur un thread dédié.
        let handle = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            handle.block_on(modpack_update::apply(
                &instances,
                &id,
                old_file.as_deref(),
                &new_file,
                new_origin,
                &cf,
                &store_root,
                &store,
                &opts,
                Some(progress),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
            ))
        })
        .await
        .map_err(|_| "mise à jour interrompue".to_string())?
        .map_err(|e| user_msg(&e))
    }

    /// Annule une mise à jour de modpack à partir de sa sauvegarde ; renvoie l'instance telle qu'elle est ensuite.
    pub async fn modpack_update_undo(&self, instance_id: &str, backup_id: &str) -> Result<Instance, String> {
        self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        let _guard = PackUpdateGuard::take(instance_id)?;
        let (instances, store, id, backup) =
            (self.instances.clone(), self.store.clone(), instance_id.to_string(), backup_id.to_string());
        let r = tokio::task::spawn_blocking(move || modpack_update::undo(&instances, &id, &backup, &store))
            .await
            .map_err(|_| "annulation interrompue".to_string())?
            .map_err(|e| user_msg(&e));
        lock(update_cache()).remove(instance_id);
        r
    }
}
