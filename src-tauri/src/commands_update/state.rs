//! État de la mise à jour et transitions entre phases.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::Update;

use super::package::Packager;
use crate::state::lock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Ready,
    /// Paquet géré ailleurs (Nix, dossier en lecture seule) : version vérifiée, mais ni téléchargée ni installée.
    AvailableManual,
    Error,
    /// Installé via le Microsoft Store : c'est lui qui livre les mises à jour, Cubelink ne vérifie rien lui-même.
    ManagedByStore,
}

/// Pure : une version trouvée est seulement proposée ; le téléchargement attend l'accord de l'utilisateur.
pub(super) fn offer_found(s: &mut UpdateState, version: String, notes: Option<String>, now: i64) {
    s.phase = UpdatePhase::Available;
    s.version = Some(version);
    s.notes = notes;
    s.downloaded = 0;
    s.total = None;
    s.message = None;
    s.last_checked = Some(now);
}

/// Pure : `update_download` n'agit que sur une version proposée (`available`).
pub(super) fn may_start_download(phase: UpdatePhase) -> bool {
    phase == UpdatePhase::Available
}

/// Pure : un téléchargement en échec revient à la version proposée, avec la raison : le joueur peut réessayer.
pub(super) fn after_download_failure(s: &mut UpdateState, msg: String) {
    s.phase = UpdatePhase::Available;
    s.message = Some(msg);
    s.downloaded = 0;
    s.total = None;
}

/// Contrat avec le front (`UpdateState` dans `src/services/types.ts`).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct UpdateState {
    pub phase: UpdatePhase,
    pub current: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub message: Option<String>,
    /// Page de la release (phase `available_manual`).
    pub url: Option<String>,
    /// Date (secondes Unix, UTC) du dernier contrôle terminé avec un verdict ; `None` tant qu'aucun n'a abouti.
    pub last_checked: Option<i64>,
}

impl UpdateState {
    pub(super) fn new(current: String, phase: UpdatePhase) -> Self {
        Self {
            phase,
            current,
            version: None,
            notes: None,
            downloaded: 0,
            total: None,
            message: None,
            url: None,
            last_checked: None,
        }
    }
}

pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Pure : verdict de `check` quand les contrôles sont désactivés. Le mode test garde `up_to_date` (E2E sans réseau) ;
/// sous le Store, Cubelink ne sait pas si le Store a livré la dernière version : il ne dit pas « à jour ».
pub(super) fn disabled_phase(store: bool) -> UpdatePhase {
    if store {
        UpdatePhase::ManagedByStore
    } else {
        UpdatePhase::UpToDate
    }
}

/// Pure : un contrôle terminé sans nouvelle version (manuel ou de fond) : « à jour », daté.
pub(super) fn after_no_update(s: &mut UpdateState, now: i64) {
    s.phase = UpdatePhase::UpToDate;
    s.message = None;
    s.last_checked = Some(now);
}

/// Pure : un contrôle en échec. Manuel : l'erreur est montrée. De fond : on revient à l'état d'avant (`prev`), sans
/// effacer un « à jour » ni une version trouvée, et sans prétendre qu'aucun contrôle n'a eu lieu.
pub(super) fn after_failure(s: &mut UpdateState, prev: &UpdateState, manual: bool, msg: String) {
    if manual {
        s.phase = UpdatePhase::Error;
        s.message = Some(msg);
    } else {
        s.phase = prev.phase;
        s.message = prev.message.clone();
    }
}

/// État partagé, géré par Tauri (`app.manage`).
pub struct UpdateCtl {
    pub(super) state: Mutex<UpdateState>,
    pub(super) update: Mutex<Option<Update>>,
    /// Paquet téléchargé, sur disque (phase `ready`).
    pub(super) pkg: Mutex<Option<PathBuf>>,
    pub(super) cache_dir: PathBuf,
    pub(super) busy: AtomicBool,
    /// Une installation est en cours (l'arrêt d'un serveur de groupe peut durer) : un second clic est refusé.
    pub(super) installing: AtomicBool,
    /// Aucune requête réseau : mode test (l'état reste `idle` / `up_to_date`) ou Store.
    pub(super) disabled: bool,
    /// Installé via le Microsoft Store (implique `disabled`) : phase `managed_by_store`.
    pub(super) store: bool,
    /// Paquet géré ailleurs : on vérifie, on ne télécharge pas.
    pub(super) packaged: Option<Packager>,
}

impl UpdateCtl {
    pub fn new(current: String, disabled: bool, store: bool, packaged: Option<Packager>, cache_dir: PathBuf) -> Self {
        let phase = if store { UpdatePhase::ManagedByStore } else { UpdatePhase::Idle };
        Self {
            state: Mutex::new(UpdateState::new(current, phase)),
            update: Mutex::new(None),
            pkg: Mutex::new(None),
            cache_dir,
            busy: AtomicBool::new(false),
            installing: AtomicBool::new(false),
            disabled: disabled || store,
            store,
            packaged,
        }
    }

    pub(super) fn snapshot(&self) -> UpdateState {
        lock(&self.state).clone()
    }

    pub(super) fn set(&self, app: &AppHandle, f: impl FnOnce(&mut UpdateState)) -> UpdateState {
        let s = {
            let mut g = lock(&self.state);
            f(&mut g);
            g.clone()
        };
        let _ = app.emit("update://state", &s);
        s
    }
}
