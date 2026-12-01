//! Réception reprenable : création, reprise du journal, pause, annulation et progression.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use core_lib::store::index::{object_rel_path, StoreIndex};
use core_lib::types::{Error, ManifestFile, Result, TransferPhase, TransferProgress};
use tokio::sync::Notify;

use super::journal::{
    journal_path, load_journal, now_unix, part_path, purge_orphans, valid_id, write_atomic, ActiveGuard, Journal,
};
use super::{ResumeConfig, RunState, JOURNAL_VERSION};
use crate::transfer::lock;
use crate::transfer::plan::Plan;
use crate::transfer::send::BlobTransport;

pub(super) struct Shared {
    pub(super) start: Instant,
    pub(super) bytes: AtomicU64,
    pub(super) files: AtomicU64,
    pub(super) files_total: u32,
    pub(super) bytes_total: u64,
    /// Plus haut volume déjà compté pour chaque fichier en cours : une nouvelle tentative qui repart de
    /// zéro (reprise intra-blob impossible côté iroh) ne fait pas reculer le compteur, elle ne le fait
    /// avancer qu'au-delà de ce qui était déjà compté.
    pub(super) high_water: Mutex<std::collections::HashMap<String, u64>>,
}

/// Réception reprenable d'un plan.
pub struct ResumableReceive<T: BlobTransport> {
    pub(super) id: String,
    pub(super) peer: String,
    pub(super) plan: Plan,
    pub(super) transport: Arc<T>,
    pub(super) store_root: PathBuf,
    pub(super) index: Arc<StoreIndex>,
    pub(super) cfg: ResumeConfig,
    pub(super) journal: Mutex<Journal>,
    pub(super) abort: AtomicBool,
    pub(super) paused: AtomicBool,
    pub(super) cancelled: AtomicBool,
    pub(super) notify: Notify,
    pub(super) state: Mutex<RunState>,
    pub(super) _guard: ActiveGuard,
}

impl<T: BlobTransport> ResumableReceive<T> {
    /// Nouveau transfert : tout journal existant pour `id` est écarté (le cache reste utilisé).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        id: &str,
        plan: Plan,
        peer: &str,
        transport: Arc<T>,
        store_root: &Path,
        index: Arc<StoreIndex>,
        cfg: ResumeConfig,
    ) -> Result<Self> {
        Self::open(id, plan, peer, transport, store_root, index, cfg, false)
    }

    /// Reprend après coupure ou arrêt de l'app : relit le journal s'il est valide, sinon repart du cache.
    #[allow(clippy::too_many_arguments)]
    pub fn recover(
        id: &str,
        plan: Plan,
        peer: &str,
        transport: Arc<T>,
        store_root: &Path,
        index: Arc<StoreIndex>,
        cfg: ResumeConfig,
    ) -> Result<Self> {
        Self::open(id, plan, peer, transport, store_root, index, cfg, true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(
        id: &str,
        plan: Plan,
        peer: &str,
        transport: Arc<T>,
        store_root: &Path,
        index: Arc<StoreIndex>,
        cfg: ResumeConfig,
        reuse: bool,
    ) -> Result<Self> {
        if !valid_id(id) {
            return Err(Error::Invalid(format!("identifiant de transfert invalide : {id:?}")));
        }
        let jpath = journal_path(store_root, id);
        let guard = ActiveGuard::acquire(jpath.clone())?;
        let _ = purge_orphans(store_root, cfg.orphan_max_age);
        let fresh = Journal {
            version: JOURNAL_VERSION,
            id: id.to_string(),
            peer: peer.to_string(),
            updated_unix: now_unix(),
            done: Vec::new(),
            partials: Vec::new(),
        };
        let journal = if reuse { load_journal(&jpath, id).unwrap_or(fresh) } else { fresh };
        if !reuse {
            for f in &plan.to_receive {
                let _ = std::fs::remove_file(part_path(store_root, &f.sha256));
            }
        }
        let me = Self {
            id: id.to_string(),
            peer: peer.to_string(),
            plan,
            transport,
            store_root: store_root.to_path_buf(),
            index,
            cfg,
            journal: Mutex::new(journal),
            abort: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            notify: Notify::new(),
            state: Mutex::new(RunState::Idle),
            _guard: guard,
        };
        me.save_journal()?;
        Ok(me)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn state(&self) -> RunState {
        *lock(&self.state)
    }

    pub(super) fn set_state(&self, s: RunState) {
        *lock(&self.state) = s;
    }

    /// Pause manuelle (join_pause) : interrompt les fichiers en cours, partiels conservés.
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        self.abort.store(true, Ordering::SeqCst);
    }

    /// Reprise manuelle (join_resume).
    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
        if !self.cancelled.load(Ordering::SeqCst) {
            self.abort.store(false, Ordering::SeqCst);
        }
        self.notify.notify_one();
    }

    /// Annulation : `run` retourne `Cancelled`, temporaires et journal sont supprimés.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.abort.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    pub(super) fn save_journal(&self) -> Result<()> {
        let mut j = lock(&self.journal);
        j.updated_unix = now_unix();
        write_atomic(
            &journal_path(&self.store_root, &self.id),
            &serde_json::to_vec_pretty(&*j).map_err(|e| Error::Other(e.to_string()))?,
        )
    }

    pub(super) fn cached(&self, f: &ManifestFile) -> bool {
        let Ok(Some(e)) = self.index.get(&f.sha256) else { return false };
        e.size == f.size && object_rel_path(&f.sha256).is_ok_and(|r| self.store_root.join(r).is_file())
    }

    /// Ce qui manque réellement : plan moins cache (a) et moins `skip_sha256`.
    pub(super) fn remaining(&self) -> Vec<ManifestFile> {
        self.plan
            .to_receive
            .iter()
            .filter(|f| !self.cfg.opts.skip_sha256.contains(&f.sha256) && !self.cached(f))
            .cloned()
            .collect()
    }

    pub(super) fn emit(
        &self,
        sh: &Shared,
        progress: &(dyn Fn(TransferProgress) + Send + Sync),
        phase: TransferPhase,
        error: Option<String>,
    ) {
        let bytes = sh.bytes.load(Ordering::Relaxed).min(sh.bytes_total);
        let secs = sh.start.elapsed().as_secs_f64();
        progress(TransferProgress {
            phase,
            files_done: sh.files.load(Ordering::Relaxed) as u32,
            files_total: sh.files_total,
            bytes_done: bytes,
            bytes_total: sh.bytes_total,
            speed_bps: if secs > 0.0 { (bytes as f64 / secs) as u64 } else { 0 },
            error,
        });
    }
}
