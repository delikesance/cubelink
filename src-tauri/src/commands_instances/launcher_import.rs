//! Import d'instances depuis un autre lanceur (Prism, Modrinth App, CurseForge App) : dossiers, verrou, commandes.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::import_launcher::{self, DetectedInstance, ImportParams, Launcher, Roots};
use core_lib::instance::{MAX_RAM_MB, MIN_RAM_MB};
use core_lib::types::Instance;

use crate::error::user_msg;
use crate::install::{ensure_game, resolve_loader_version, JavaSetting, Progress};
use crate::state::AppState;

/// Dossiers où chercher les autres lanceurs : le profil de l'utilisateur, ou le dossier de test en mode test.
pub(super) fn launcher_roots() -> Roots {
    let h = crate::test_hooks::hooks();
    match (&h.launcher_home, h.test_mode) {
        (Some(home), true) => Roots {
            appdata: Some(home.join("AppData")),
            home: Some(home.clone()),
            data_home: Some(home.join(".local/share")),
        },
        _ => Roots::from_env(),
    }
}

/// Imports d'instances d'un autre lanceur en cours (une instance source n'est importée qu'une fois à la fois).
pub(super) static LAUNCHER_IMPORTS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

pub(super) struct LauncherImportGuard(PathBuf);

impl LauncherImportGuard {
    pub(super) fn begin(path: &Path) -> Option<Self> {
        let mut running = LAUNCHER_IMPORTS.lock().unwrap_or_else(|e| e.into_inner());
        if running.iter().any(|p| p == path) {
            return None;
        }
        running.push(path.to_path_buf());
        Some(Self(path.to_path_buf()))
    }
}

impl Drop for LauncherImportGuard {
    fn drop(&mut self) {
        LAUNCHER_IMPORTS.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != self.0);
    }
}

impl AppState {
    /// Instances trouvées chez Prism, la Modrinth App et la CurseForge App (dossiers habituels), ou dans le dossier `path`
    /// choisi à la main. Lecture seule.
    pub async fn launcher_import_scan(&self, path: Option<String>) -> Result<Vec<DetectedInstance>, String> {
        let folder = match path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
            Some(p) => {
                let f = PathBuf::from(p);
                if !f.is_dir() {
                    return Err("ce dossier est introuvable".into());
                }
                Some(f)
            }
            None => None,
        };
        let roots = launcher_roots();
        tokio::task::spawn_blocking(move || match folder {
            Some(f) => import_launcher::scan_folder(&f),
            None => import_launcher::scan_known(&roots),
        })
        .await
        .map_err(|_| "recherche interrompue".to_string())
    }

    /// Importe l'instance du dossier `path`. Elle est relue sur le disque (aucune confiance dans ce que l'interface a reçu
    /// d'une recherche), copiée sans jamais modifier la source, puis le jeu est préparé comme pour une instance neuve.
    pub async fn launcher_import_run(
        &self,
        path: &str,
        launcher: Launcher,
        name: Option<String>,
        ram_mb: Option<u32>,
    ) -> Result<Instance, String> {
        let ram_mb = ram_mb.unwrap_or(core_lib::instance::RAM_DEFAULT);
        if ram_mb != core_lib::instance::RAM_DEFAULT && !(MIN_RAM_MB..=MAX_RAM_MB).contains(&ram_mb) {
            return Err(format!("la mémoire doit être comprise entre {MIN_RAM_MB} et {MAX_RAM_MB} Mo"));
        }
        let folder = PathBuf::from(path.trim());
        let key = folder.canonicalize().map_err(|_| "le dossier de l'instance est introuvable".to_string())?;
        let _running = LauncherImportGuard::begin(&key).ok_or("cette instance est déjà en cours d'import")?;
        let mut det = {
            let f = key.clone();
            tokio::task::spawn_blocking(move || import_launcher::load_instance(&f, launcher))
                .await
                .map_err(|_| "import interrompu".to_string())?
                .map_err(|e| user_msg(&e))?
        };
        if det.unsupported.is_none() {
            // Version du loader absente chez l'autre lanceur : la recommandée, cherchée AVANT de copier des Go de mondes.
            det.loader.version = resolve_loader_version(&det.minecraft, &det.loader).await.map_err(|e| user_msg(&e))?;
        }
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        let (instances, index, store_root) = (self.instances.clone(), self.store.clone(), self.paths.store.clone());
        let emit = self.emit.clone();
        let progress: core_lib::mrpack::FilesProgress = Arc::new(move |d, t| {
            emit("browse://progress", serde_json::json!({ "done": d, "total": t, "label": "Import de l'instance" }))
        });
        let params = ImportParams { name, ram_mb, ..ImportParams::default() };
        let inst = tokio::task::spawn_blocking(move || {
            import_launcher::import_instance(
                &det,
                &params,
                &instances,
                &store_root,
                &index,
                Some(progress),
                Arc::new(AtomicBool::new(false)),
            )
        })
        .await
        .map_err(|_| "import interrompu".to_string())?
        .map_err(|e| user_msg(&e))?;
        let noop: Progress = Arc::new(|_| {});
        let java_setting = JavaSetting::for_instance(inst.java_path.as_deref(), self.settings_get().java_path);
        if let Err(e) = ensure_game(&self.paths, &inst, java_setting, noop).await {
            let _ = self.instances.delete(&inst.id);
            return Err(user_msg(&e));
        }
        // Illustration : recherche silencieuse par nom, meilleur effort (hors ligne ou sans résultat, l'instance est rendue telle quelle).
        let art =
            tokio::time::timeout(std::time::Duration::from_secs(20), self.instances_art_lookup(&inst.id, true)).await;
        Ok(art.ok().and_then(Result::ok).unwrap_or(inst))
    }
}
