//! Tâche N13 : reprise après coupure, couche autonome par-dessus `BlobTransport` (send.rs) et le magasin.
//!
//! Journal `<store_root>/.transfers/<id>.json` (écriture atomique), fichiers partiels
//! `<store_root>/.tmp/<sha256>.resume.part`. Le journal n'est JAMAIS cru sur parole : à chaque
//! tentative, le préfixe déjà présent est re-haché et comparé au hash du journal ; en cas de doute le
//! partiel est supprimé. Le sha256 final et la taille du manifeste sont toujours vérifiés.
//! Intégrité : jamais de nouvelle tentative (`Error::Integrity`), ni pour `Error::Cancelled`.

use std::collections::HashSet;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use core_lib::store::hash::{sha256_reader, verify_file};
use core_lib::store::index::{object_rel_path, StoreIndex};
use core_lib::types::{Error, ManifestFile, Result, TransferPhase, TransferProgress};
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::lock;
use super::plan::Plan;
use super::recv::{RecvOptions, RecvSummary};
use super::send::{BlobTransport, FetchRequest};

/// Version du format de journal ; un autre numéro est ignoré.
pub const JOURNAL_VERSION: u32 = 1;
/// Âge par défaut au-delà duquel un journal orphelin est purgé : 7 jours.
pub const DEFAULT_ORPHAN_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// Backoff exponentiel plafonné avec gigue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RetryPolicy {
    /// Nombre maximal de nouvelles tentatives consécutives sans progrès.
    pub max_retries: u32,
    pub base: Duration,
    pub cap: Duration,
    /// Gigue relative, 0.0 à 1.0 : le délai varie de ±`jitter`.
    pub jitter: f64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_retries: 8, base: Duration::from_millis(500), cap: Duration::from_secs(30), jitter: 0.25 }
    }
}

impl RetryPolicy {
    /// Délai avant la nouvelle tentative `retry` (0 = première) ; `unit` dans [0, 1] pilote la gigue.
    pub fn delay_for(&self, retry: u32, unit: f64) -> Duration {
        let raw = self.base.as_secs_f64() * 2f64.powi(retry.min(30) as i32);
        let j = self.jitter.clamp(0.0, 1.0);
        let factor = 1.0 + j * (2.0 * unit.clamp(0.0, 1.0) - 1.0);
        Duration::from_secs_f64((raw * factor).min(self.cap.as_secs_f64()).max(0.0))
    }
}

/// Attente injectable (temps simulé en test).
pub type SleepFn = Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Configuration d'un transfert reprenable.
#[derive(Clone)]
pub struct ResumeConfig {
    pub opts: RecvOptions,
    pub retry: RetryPolicy,
    pub orphan_max_age: Duration,
    pub sleeper: SleepFn,
}

impl Default for ResumeConfig {
    fn default() -> Self {
        Self {
            opts: RecvOptions::default(),
            retry: RetryPolicy::default(),
            orphan_max_age: DEFAULT_ORPHAN_MAX_AGE,
            sleeper: Arc::new(|d| Box::pin(tokio::time::sleep(d))),
        }
    }
}

/// État observable du transfert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Idle,
    Running,
    Paused,
    Done,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct DoneEntry {
    sha256: String,
    size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Partial {
    sha256: String,
    /// Longueur du préfixe à l'écriture du journal.
    offset: u64,
    /// sha256 de ces `offset` premiers octets : vérifié avant toute reprise.
    prefix_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Journal {
    version: u32,
    id: String,
    peer: String,
    updated_unix: u64,
    done: Vec<DoneEntry>,
    partials: Vec<Partial>,
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn journal_dir(store_root: &Path) -> PathBuf {
    store_root.join(".transfers")
}

fn journal_path(store_root: &Path, id: &str) -> PathBuf {
    journal_dir(store_root).join(format!("{id}.json"))
}

fn part_path(store_root: &Path, sha256: &str) -> PathBuf {
    store_root.join(".tmp").join(format!("{sha256}.resume.part"))
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp{:08x}", rand::random::<u32>()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(res?)
}

/// Lit un journal ; corrompu, d'une autre version ou d'un autre identifiant : `None`.
fn load_journal(path: &Path, id: &str) -> Option<Journal> {
    let data = std::fs::read(path).ok()?;
    let j: Journal = serde_json::from_slice(&data).ok()?;
    (j.version == JOURNAL_VERSION && j.id == id).then_some(j)
}

/// Re-hache les `offset` premiers octets de `path` ; si le hash correspond, tronque à `offset`.
fn verify_and_truncate(path: &Path, offset: u64, expected: &str) -> Result<bool> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    if f.metadata()?.len() < offset {
        return Ok(false);
    }
    if sha256_reader((&f).take(offset))? != expected {
        return Ok(false);
    }
    f.set_len(offset)?;
    Ok(true)
}

fn prefix_hash(path: &Path, len: u64) -> Result<String> {
    sha256_reader(std::fs::File::open(path)?.take(len))
}

/// Un seul transfert actif par journal (donc par identifiant et magasin).
static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

struct ActiveGuard(PathBuf);

impl ActiveGuard {
    fn acquire(path: PathBuf) -> Result<Self> {
        if lock(&ACTIVE).insert(path.clone()) {
            Ok(Self(path))
        } else {
            Err(Error::Invalid("un transfert est déjà actif pour cet identifiant".into()))
        }
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        lock(&ACTIVE).remove(&self.0);
    }
}

/// Purge les journaux (et partiels associés) plus vieux que `max_age`, hors transferts actifs, ainsi que
/// les partiels orphelins du même âge. Retourne le nombre de journaux supprimés.
pub fn purge_orphans(store_root: &Path, max_age: Duration) -> Result<usize> {
    let old = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > max_age)
    };
    let mut removed = 0;
    if let Ok(rd) = std::fs::read_dir(journal_dir(store_root)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") || lock(&ACTIVE).contains(&p) || !old(&p) {
                continue;
            }
            if let Some(j) = std::fs::read(&p).ok().and_then(|d| serde_json::from_slice::<Journal>(&d).ok()) {
                for part in &j.partials {
                    if object_rel_path(&part.sha256).is_ok() {
                        let _ = std::fs::remove_file(part_path(store_root, &part.sha256));
                    }
                }
            }
            if std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(store_root.join(".tmp")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.to_string_lossy().ends_with(".resume.part") && old(&p) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    Ok(removed)
}

struct Shared {
    start: Instant,
    bytes: AtomicU64,
    files: AtomicU64,
    files_total: u32,
    bytes_total: u64,
    /// Plus haut volume déjà compté pour chaque fichier en cours : une nouvelle tentative qui repart de
    /// zéro (reprise intra-blob impossible côté iroh) ne fait pas reculer le compteur, elle ne le fait
    /// avancer qu'au-delà de ce qui était déjà compté.
    high_water: Mutex<std::collections::HashMap<String, u64>>,
}

/// Réception reprenable d'un plan.
pub struct ResumableReceive<T: BlobTransport> {
    id: String,
    peer: String,
    plan: Plan,
    transport: Arc<T>,
    store_root: PathBuf,
    index: Arc<StoreIndex>,
    cfg: ResumeConfig,
    journal: Mutex<Journal>,
    abort: AtomicBool,
    paused: AtomicBool,
    cancelled: AtomicBool,
    notify: Notify,
    state: Mutex<RunState>,
    _guard: ActiveGuard,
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
    fn open(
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

    fn set_state(&self, s: RunState) {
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

    fn save_journal(&self) -> Result<()> {
        let mut j = lock(&self.journal);
        j.updated_unix = now_unix();
        write_atomic(
            &journal_path(&self.store_root, &self.id),
            &serde_json::to_vec_pretty(&*j).map_err(|e| Error::Other(e.to_string()))?,
        )
    }

    fn cached(&self, f: &ManifestFile) -> bool {
        let Ok(Some(e)) = self.index.get(&f.sha256) else { return false };
        e.size == f.size && object_rel_path(&f.sha256).is_ok_and(|r| self.store_root.join(r).is_file())
    }

    /// Ce qui manque réellement : plan moins cache (a) et moins `skip_sha256`.
    fn remaining(&self) -> Vec<ManifestFile> {
        self.plan
            .to_receive
            .iter()
            .filter(|f| !self.cfg.opts.skip_sha256.contains(&f.sha256) && !self.cached(f))
            .cloned()
            .collect()
    }

    fn emit(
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

    /// Exécute le transfert jusqu'au bout (reprises automatiques comprises).
    pub async fn run(&self, progress: &(dyn Fn(TransferProgress) + Send + Sync)) -> Result<RecvSummary> {
        let sh = Shared {
            start: Instant::now(),
            bytes: AtomicU64::new(0),
            files: AtomicU64::new(0),
            files_total: self.plan.to_receive.len() as u32,
            bytes_total: self.plan.to_receive_bytes,
            high_water: Mutex::new(Default::default()),
        };
        // Fichiers déjà en cache (reprise, nouvel essai) : comptés d'emblée, jamais retransférés.
        let todo = self.remaining().len();
        let rem_bytes: u64 = self.remaining().iter().map(|f| f.size).sum();
        sh.bytes.store(sh.bytes_total.saturating_sub(rem_bytes), Ordering::Relaxed);
        sh.files.store((self.plan.to_receive.len() - todo) as u64, Ordering::Relaxed);
        self.set_state(RunState::Running);
        let r = self.drive(&sh, progress).await;
        match &r {
            Ok(_) => {
                self.set_state(RunState::Done);
                let _ = std::fs::remove_file(journal_path(&self.store_root, &self.id));
                self.emit(&sh, progress, TransferPhase::Done, None);
            }
            Err(Error::Cancelled) => {
                self.set_state(RunState::Cancelled);
                self.cleanup_all();
                self.emit(&sh, progress, TransferPhase::Failed, Some(Error::Cancelled.to_string()));
            }
            Err(e) => {
                self.set_state(RunState::Failed);
                self.emit(&sh, progress, TransferPhase::Failed, Some(e.to_string()));
            }
        }
        r
    }

    async fn wait_if_paused(&self, sh: &Shared, progress: &(dyn Fn(TransferProgress) + Send + Sync)) -> Result<()> {
        loop {
            if self.cancelled.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            if !self.paused.load(Ordering::SeqCst) {
                self.set_state(RunState::Running);
                return Ok(());
            }
            if self.state() != RunState::Paused {
                self.set_state(RunState::Paused);
                self.emit(sh, progress, TransferPhase::Paused, None);
            }
            self.notify.notified().await;
        }
    }

    async fn drive(&self, sh: &Shared, progress: &(dyn Fn(TransferProgress) + Send + Sync)) -> Result<RecvSummary> {
        let o = &self.cfg.opts;
        if let Some(f) = self.plan.to_receive.iter().find(|f| f.size > o.max_file_bytes) {
            return Err(Error::Invalid(format!("fichier trop volumineux : {:?} ({} octets)", f.path, f.size)));
        }
        if sh.bytes_total > o.max_total_bytes {
            return Err(Error::Invalid(format!("transfert trop volumineux : {} octets", sh.bytes_total)));
        }
        tokio::fs::create_dir_all(self.store_root.join(".tmp")).await?;
        self.emit(sh, progress, TransferPhase::Preparing, None);
        let mut summary = RecvSummary::default();
        let mut retries = 0u32;
        loop {
            self.wait_if_paused(sh, progress).await?;
            let mut remaining = self.remaining();
            // Les plus gros d'abord : un gros mod parti en dernier finirait seul et laisserait le lien sous-utilisé.
            remaining.sort_by_key(|f| std::cmp::Reverse(f.size));
            if remaining.is_empty() {
                return Ok(summary);
            }
            let before = sh.bytes.load(Ordering::Relaxed);
            let res = self.attempt(&remaining, sh, progress, &mut summary).await;
            let Err(err) = res else { continue };
            if matches!(err, Error::Cancelled) && self.cancelled.load(Ordering::SeqCst) {
                return Err(err);
            }
            self.checkpoint(&remaining).await;
            match err {
                Error::Cancelled if self.paused.load(Ordering::SeqCst) => continue,
                Error::Network(_) | Error::Cancelled => {
                    if sh.bytes.load(Ordering::Relaxed) > before {
                        retries = 0;
                    }
                    if retries >= self.cfg.retry.max_retries {
                        return Err(err);
                    }
                    let d = self.cfg.retry.delay_for(retries, rand::random::<f64>());
                    retries += 1;
                    (self.cfg.sleeper)(d).await;
                }
                e => return Err(e),
            }
        }
    }

    async fn attempt(
        &self,
        remaining: &[ManifestFile],
        sh: &Shared,
        progress: &(dyn Fn(TransferProgress) + Send + Sync),
        summary: &mut RecvSummary,
    ) -> Result<()> {
        // `FuturesUnordered` + boucle explicite (et non `stream::iter(..).map(closure).buffer_unordered`) :
        // la fermeture empruntante rendait le futur de `run` non prouvé `Send` (HRTB), cf. `run_future_is_send`.
        let max = self.cfg.opts.concurrency.max(1);
        let mut pending = remaining.iter();
        let mut inflight = FuturesUnordered::new();
        loop {
            while inflight.len() < max {
                let Some(f) = pending.next() else { break };
                inflight.push(self.fetch_one(f, sh, progress));
            }
            let Some(r) = inflight.next().await else { break };
            let size = r?;
            summary.files += 1;
            summary.bytes += size;
        }
        Ok(())
    }

    /// Prépare le partiel : vérifie le préfixe contre le journal, tronque ; retourne l'offset sûr.
    async fn prepare_partial(&self, f: &ManifestFile) -> Result<u64> {
        let path = part_path(&self.store_root, &f.sha256);
        let Ok(meta) = tokio::fs::metadata(&path).await else { return Ok(0) };
        let entry = lock(&self.journal).partials.iter().find(|p| p.sha256 == f.sha256).cloned();
        if let Some(e) = entry {
            if e.offset > 0 && e.offset < f.size && e.offset <= meta.len() {
                let p = path.clone();
                let ok = tokio::task::spawn_blocking(move || verify_and_truncate(&p, e.offset, &e.prefix_sha256))
                    .await
                    .map_err(|e| Error::Other(e.to_string()))?
                    .unwrap_or(false);
                if ok {
                    return Ok(e.offset);
                }
            }
        }
        let _ = tokio::fs::remove_file(&path).await;
        Ok(0)
    }

    async fn fetch_one(
        &self,
        f: &ManifestFile,
        sh: &Shared,
        progress: &(dyn Fn(TransferProgress) + Send + Sync),
    ) -> Result<u64> {
        if self.abort.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let rel = object_rel_path(&f.sha256)?;
        let part = part_path(&self.store_root, &f.sha256);
        let offset = self.prepare_partial(f).await?;
        // Compte `cum` octets pour ce fichier, mais seulement au-delà du plus haut volume déjà compté.
        let credit = |cum: u64| {
            let cum = cum.min(f.size);
            let mut hw = lock(&sh.high_water);
            let seen = hw.entry(f.sha256.clone()).or_insert(0);
            if cum > *seen {
                sh.bytes.fetch_add(cum - *seen, Ordering::Relaxed);
                *seen = cum;
            }
        };
        credit(offset);
        let got = AtomicU64::new(offset);
        let req = FetchRequest { sha256: f.sha256.clone(), size: f.size, dest: part.clone(), resume_from: offset };
        let on_bytes = |n: u64| {
            credit(got.fetch_add(n, Ordering::Relaxed) + n);
            self.emit(sh, progress, TransferPhase::Receiving, None);
        };
        self.transport.fetch(&self.peer, &req, &on_bytes, &self.abort).await?;

        let actual = tokio::fs::metadata(&part).await?.len();
        if actual != f.size {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(Error::Integrity {
                expected: format!("{} octets", f.size),
                actual: format!("{actual} octets"),
            });
        }
        self.emit(sh, progress, TransferPhase::Verifying, None);
        let (vp, vf) = (part.clone(), f.clone());
        let v = tokio::task::spawn_blocking(move || {
            verify_file(&vp, &vf.sha256).and_then(|()| super::recv::verify_claims(&vp, &vf))
        })
        .await
        .map_err(|e| Error::Other(format!("vérification : {e}")))?;
        if let Err(e) = v {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
        let dest = self.store_root.join(&rel);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::rename(&part, &dest).await?;
        self.index.insert(&f.sha256, &rel, f.size)?;
        {
            let mut j = lock(&self.journal);
            j.partials.retain(|p| p.sha256 != f.sha256);
            j.done.push(DoneEntry { sha256: f.sha256.clone(), size: f.size });
        }
        self.save_journal()?;
        credit(f.size);
        lock(&sh.high_water).remove(&f.sha256);
        sh.files.fetch_add(1, Ordering::Relaxed);
        self.emit(sh, progress, TransferPhase::Receiving, None);
        Ok(f.size)
    }

    /// Après une tentative interrompue : consigne chaque partiel (longueur réelle + hash du préfixe).
    async fn checkpoint(&self, remaining: &[ManifestFile]) {
        for f in remaining {
            let path = part_path(&self.store_root, &f.sha256);
            let len = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
            let hash = if len > 0 && len < f.size {
                let p = path.clone();
                tokio::task::spawn_blocking(move || prefix_hash(&p, len)).await.ok().and_then(|r| r.ok())
            } else {
                None
            };
            if len >= f.size {
                let _ = tokio::fs::remove_file(&path).await;
            }
            let mut j = lock(&self.journal);
            j.partials.retain(|p| p.sha256 != f.sha256);
            if let Some(h) = hash {
                j.partials.push(Partial { sha256: f.sha256.clone(), offset: len, prefix_sha256: h });
            }
        }
        let _ = self.save_journal();
    }

    fn cleanup_all(&self) {
        for f in &self.plan.to_receive {
            let _ = std::fs::remove_file(part_path(&self.store_root, &f.sha256));
        }
        let _ = std::fs::remove_file(journal_path(&self.store_root, &self.id));
    }
}

#[cfg(test)]
mod tests;
