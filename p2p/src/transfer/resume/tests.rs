use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use core_lib::store::index::StoreIndex;
use core_lib::types::{Error, ManifestFile, Result, TransferPhase, TransferProgress};

use super::journal::{journal_dir, journal_path, part_path};
use super::{purge_orphans, ResumableReceive, ResumeConfig, RetryPolicy, RunState, DEFAULT_ORPHAN_MAX_AGE};
use crate::transfer::plan::Plan;
use crate::transfer::recv::RecvOptions;
use crate::transfer::send::tests::sha;
use crate::transfer::send::Host;
use crate::transfer::send::{BlobTransport, FetchRequest};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicUsize;

/// Transport de test : sert des contenus en mémoire, honore `resume_from`, coupe après N octets
/// (une coupure par appel, dans l'ordre) et compte les octets réellement transférés.
#[derive(Default)]
struct Flaky {
    data: HashMap<String, Vec<u8>>,
    cuts: Mutex<VecDeque<u64>>,
    sent: AtomicU64,
    calls: AtomicUsize,
    /// Imite iroh : ignore `resume_from`, retransmet le fichier entier (reprise intra-blob impossible).
    no_resume: bool,
}

impl BlobTransport for Flaky {
    async fn serve(&self, _host: Arc<Host>) -> Result<()> {
        Ok(())
    }
    async fn fetch(
        &self,
        _peer: &str,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        self.calls.fetch_add(1, Ordering::SeqCst);
        let data = self.data.get(&req.sha256).ok_or_else(|| Error::NotFound(req.sha256.clone()))?;
        let mut budget = self.cuts.lock().unwrap().pop_front().unwrap_or(u64::MAX);
        let resume_from = if self.no_resume { 0 } else { req.resume_from };
        let mut out = if resume_from > 0 {
            tokio::fs::OpenOptions::new().append(true).open(&req.dest).await?
        } else {
            tokio::fs::File::create(&req.dest).await?
        };
        let mut pos = resume_from as usize;
        while pos < data.len() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if budget == 0 {
                out.flush().await?;
                return Err(Error::Network("coupure".into()));
            }
            let n = 250.min(data.len() - pos).min(budget.min(usize::MAX as u64) as usize);
            out.write_all(&data[pos..pos + n]).await?;
            pos += n;
            budget -= n as u64;
            self.sent.fetch_add(n as u64, Ordering::SeqCst);
            on_bytes(n as u64);
            tokio::task::yield_now().await;
        }
        out.flush().await?;
        Ok(())
    }
}

struct Fx {
    store: tempfile::TempDir,
    index: Arc<StoreIndex>,
    plan: Plan,
    contents: Vec<Vec<u8>>,
}

fn fx() -> Fx {
    let store = tempfile::tempdir().unwrap();
    let index = Arc::new(StoreIndex::open(store.path().join("index.db")).unwrap());
    let mut contents = Vec::new();
    let mut to_receive = Vec::new();
    for (i, len) in [6000usize, 3000, 2000].iter().enumerate() {
        let d: Vec<u8> = (0..*len).map(|j| (j * 7 + i * 13) as u8).collect();
        to_receive.push(ManifestFile {
            path: format!("mods/m{i}.jar"),
            size: d.len() as u64,
            sha256: sha(&d),
            sha1: None,
            cf_fingerprint: None,
        });
        contents.push(d);
    }
    let bytes = to_receive.iter().map(|f| f.size).sum();
    let plan = Plan { to_receive_count: 3, to_receive_bytes: bytes, total_bytes: bytes, to_receive, ..Plan::default() };
    Fx { store, index, plan, contents }
}

fn transport(fx: &Fx, cuts: &[u64]) -> Arc<Flaky> {
    let data = fx.plan.to_receive.iter().zip(&fx.contents).map(|(f, d)| (f.sha256.clone(), d.clone())).collect();
    Arc::new(Flaky { data, cuts: Mutex::new(cuts.iter().copied().collect()), ..Flaky::default() })
}

fn instant_cfg(max_retries: u32, log: Arc<Mutex<Vec<Duration>>>) -> ResumeConfig {
    ResumeConfig {
        opts: RecvOptions { concurrency: 1, ..RecvOptions::default() },
        retry: RetryPolicy { max_retries, base: Duration::from_secs(1), cap: Duration::from_secs(5), jitter: 0.0 },
        orphan_max_age: DEFAULT_ORPHAN_MAX_AGE,
        sleeper: Arc::new(move |d| {
            log.lock().unwrap().push(d);
            Box::pin(async {})
        }),
    }
}

fn quiet(_: TransferProgress) {}

fn mk(fx: &Fx, id: &str, t: &Arc<Flaky>, cfg: ResumeConfig, reuse: bool) -> Result<ResumableReceive<Flaky>> {
    let f = if reuse { ResumableReceive::recover } else { ResumableReceive::start };
    f(id, fx.plan.clone(), "hote", t.clone(), fx.store.path(), fx.index.clone(), cfg)
}

fn check_installed(fx: &Fx) {
    for (f, d) in fx.plan.to_receive.iter().zip(&fx.contents) {
        let e = fx.index.get(&f.sha256).unwrap().unwrap();
        assert_eq!(&std::fs::read(fx.store.path().join(e.rel_path)).unwrap(), d);
    }
}

#[tokio::test]
async fn cut_then_auto_resume_transfers_only_the_rest() {
    let fx = fx();
    let t = transport(&fx, &[4000]); // coupe au milieu du 1er fichier
    let log = Arc::new(Mutex::new(vec![]));
    let rc = mk(&fx, "t1", &t, instant_cfg(3, log.clone()), false).unwrap();
    let s = rc.run(&quiet).await.unwrap();
    assert_eq!(s.files, 3);
    assert_eq!(t.sent.load(Ordering::SeqCst), fx.plan.to_receive_bytes, "aucun octet transféré deux fois");
    assert_eq!(log.lock().unwrap().len(), 1);
    check_installed(&fx);
    assert!(!journal_path(fx.store.path(), "t1").exists());
    assert_eq!(rc.state(), RunState::Done);
}

/// Non-régression (bogue « le compteur retombe, files_done=0, tout est retransféré ») : avec un transport qui
/// ne reprend pas à l'intérieur d'un fichier, les fichiers COMPLETS ne sont jamais retransférés et ni les
/// octets ni les fichiers comptés ne reculent.
#[tokio::test]
async fn no_intra_file_resume_keeps_counters_monotone_and_done_files() {
    let fx = fx();
    let mut t = Arc::try_unwrap(transport(&fx, &[u64::MAX, 1500, 800])).ok().unwrap();
    t.no_resume = true; // fichier 0 entier, fichier 1 coupé à 1500 puis fichier 1 recoupé à 800
    let t = Arc::new(t);
    let log = Arc::new(Mutex::new(vec![]));
    let seen = Mutex::new(Vec::<(u64, u32)>::new());
    let rec = |p: TransferProgress| seen.lock().unwrap().push((p.bytes_done, p.files_done));
    let rc = mk(&fx, "nr", &t, instant_cfg(5, log), false).unwrap();
    rc.run(&rec).await.unwrap();
    let seen = seen.lock().unwrap();
    let (mut mb, mut mf) = (0, 0);
    for &(b, f) in seen.iter() {
        assert!(b >= mb && f >= mf, "compteur en recul : ({b},{f}) après ({mb},{mf})");
        (mb, mf) = (b, f);
    }
    assert_eq!((mb, mf), (fx.plan.to_receive_bytes, 3));
    // fichier 0 (6000 o) transféré une seule fois ; seuls les fichiers coupés sont repris depuis zéro
    let f1 = 3000u64;
    assert_eq!(t.sent.load(Ordering::SeqCst), 6000 + 1500 + 800 + f1 + 2000);
    check_installed(&fx);
}

/// Nouvel essai (journal écarté, cache conservé) : les fichiers déjà vérifiés sont comptés dès le départ.
#[tokio::test]
async fn fresh_run_counts_cached_files_from_the_start() {
    let fx = fx();
    let t = transport(&fx, &[u64::MAX, 100]);
    let r = mk(&fx, "c1", &t, instant_cfg(0, Arc::default()), false).unwrap().run(&quiet).await;
    assert!(matches!(r, Err(Error::Network(_))));
    let t2 = transport(&fx, &[]);
    let first = Mutex::new(None::<(u64, u32)>);
    let rec = |p: TransferProgress| {
        first.lock().unwrap().get_or_insert((p.bytes_done, p.files_done));
    };
    mk(&fx, "c1", &t2, instant_cfg(0, Arc::default()), false).unwrap().run(&rec).await.unwrap();
    assert_eq!(first.lock().unwrap().unwrap(), (6000, 1), "fichier 0 déjà en cache");
    assert_eq!(t2.sent.load(Ordering::SeqCst), 3000 + 2000);
}

#[tokio::test]
async fn restart_of_app_resumes_from_journal() {
    let fx = fx();
    let t = transport(&fx, &[4000]);
    let log = Arc::new(Mutex::new(vec![]));
    let r = mk(&fx, "t2", &t, instant_cfg(0, log.clone()), false).unwrap().run(&quiet).await;
    assert!(matches!(r, Err(Error::Network(_))));
    assert!(journal_path(fx.store.path(), "t2").exists());
    // « redémarrage » : nouvel objet, nouveau transport
    let t2 = transport(&fx, &[]);
    let rc = mk(&fx, "t2", &t2, instant_cfg(0, log), true).unwrap();
    rc.run(&quiet).await.unwrap();
    assert_eq!(t.sent.load(Ordering::SeqCst) + t2.sent.load(Ordering::SeqCst), fx.plan.to_receive_bytes);
    assert!(t2.sent.load(Ordering::SeqCst) < fx.plan.to_receive_bytes);
    check_installed(&fx);
}

#[tokio::test]
async fn corrupted_journal_is_ignored_and_cache_is_used() {
    let fx = fx();
    let t = transport(&fx, &[4000]);
    let log = Arc::new(Mutex::new(vec![]));
    let _ = mk(&fx, "t3", &t, instant_cfg(0, log.clone()), false).unwrap().run(&quiet).await;
    std::fs::write(journal_path(fx.store.path(), "t3"), b"{ pas du json").unwrap();
    let t2 = transport(&fx, &[]);
    mk(&fx, "t3", &t2, instant_cfg(0, log.clone()), true).unwrap().run(&quiet).await.unwrap();
    // le partiel n est plus vérifiable : tout est redemandé
    assert_eq!(t2.sent.load(Ordering::SeqCst), 6000 + 3000 + 2000);
    check_installed(&fx);
    // journal d'une autre version : idem
    let fx2 = self::fx();
    let t = transport(&fx2, &[4000]);
    let _ = mk(&fx2, "v", &t, instant_cfg(0, log.clone()), false).unwrap().run(&quiet).await;
    let p = journal_path(fx2.store.path(), "v");
    let txt = std::fs::read_to_string(&p).unwrap().replace("\"version\": 1", "\"version\": 99");
    std::fs::write(&p, txt).unwrap();
    let t2 = transport(&fx2, &[]);
    mk(&fx2, "v", &t2, instant_cfg(0, log), true).unwrap().run(&quiet).await.unwrap();
    assert_eq!(t2.sent.load(Ordering::SeqCst), 11000);
}

#[tokio::test]
async fn altered_partial_is_detected_and_refetched() {
    let fx = fx();
    let t = transport(&fx, &[4000]);
    let log = Arc::new(Mutex::new(vec![]));
    let _ = mk(&fx, "t4", &t, instant_cfg(0, log.clone()), false).unwrap().run(&quiet).await;
    let part = part_path(fx.store.path(), &fx.plan.to_receive[0].sha256);
    let mut b = std::fs::read(&part).unwrap();
    assert_eq!(b.len(), 4000);
    b[10] ^= 0xff;
    std::fs::write(&part, b).unwrap();
    let t2 = transport(&fx, &[]);
    mk(&fx, "t4", &t2, instant_cfg(0, log), true).unwrap().run(&quiet).await.unwrap();
    assert_eq!(t2.sent.load(Ordering::SeqCst), 6000 + 3000 + 2000, "fichier altéré retransféré en entier");
    check_installed(&fx);
}

#[tokio::test]
async fn backoff_is_exponential_capped_and_bounded() {
    let fx = fx();
    let t = transport(&fx, &[0, 0, 0, 0, 0]);
    let log = Arc::new(Mutex::new(vec![]));
    mk(&fx, "t5", &t, instant_cfg(5, log.clone()), false).unwrap().run(&quiet).await.unwrap();
    let secs: Vec<u64> = log.lock().unwrap().iter().map(|d| d.as_secs()).collect();
    assert_eq!(secs, vec![1, 2, 4, 5, 5]);
    // épuisement des tentatives
    let fx = self::fx();
    let t = transport(&fx, &[0, 0, 0, 0]);
    let log = Arc::new(Mutex::new(vec![]));
    let r = mk(&fx, "t5b", &t, instant_cfg(2, log.clone()), false).unwrap().run(&quiet).await;
    assert!(matches!(r, Err(Error::Network(_))));
    assert_eq!(log.lock().unwrap().len(), 2);
    // gigue : bornes
    let p = RetryPolicy { max_retries: 1, base: Duration::from_secs(2), cap: Duration::from_secs(100), jitter: 0.5 };
    assert_eq!(p.delay_for(1, 0.0), Duration::from_secs(2));
    assert_eq!(p.delay_for(1, 0.5), Duration::from_secs(4));
    assert_eq!(p.delay_for(1, 1.0), Duration::from_secs(6));
    assert_eq!(p.delay_for(20, 1.0), Duration::from_secs(100));
}

#[tokio::test]
async fn pause_and_resume() {
    let fx = fx();
    let t = transport(&fx, &[]);
    let log = Arc::new(Mutex::new(vec![]));
    let rc = mk(&fx, "t6", &t, instant_cfg(1, log.clone()), false).unwrap();
    let fired = AtomicBool::new(false);
    let cb = |p: TransferProgress| {
        if p.phase == TransferPhase::Receiving && p.bytes_done > 1000 && !fired.swap(true, Ordering::SeqCst) {
            rc.pause();
        }
    };
    let watcher = async {
        while rc.state() != RunState::Paused {
            tokio::task::yield_now().await;
        }
        let sent = t.sent.load(Ordering::SeqCst);
        assert!(sent < fx.plan.to_receive_bytes);
        tokio::task::yield_now().await;
        assert_eq!(t.sent.load(Ordering::SeqCst), sent, "rien ne circule en pause");
        rc.resume();
    };
    let (r, ()) = tokio::join!(rc.run(&cb), watcher);
    r.unwrap();
    assert_eq!(t.sent.load(Ordering::SeqCst), fx.plan.to_receive_bytes);
    assert!(log.lock().unwrap().is_empty(), "la pause n'est pas une erreur réseau");
    check_installed(&fx);
}

#[tokio::test]
async fn cancel_cleans_temporaries_and_journal() {
    let fx = fx();
    let t = transport(&fx, &[]);
    let log = Arc::new(Mutex::new(vec![]));
    let rc = mk(&fx, "t7", &t, instant_cfg(1, log), false).unwrap();
    let cb = |p: TransferProgress| {
        if p.bytes_done > 7000 {
            rc.cancel();
        }
    };
    let r = rc.run(&cb).await;
    assert!(matches!(r, Err(Error::Cancelled)));
    let parts = std::fs::read_dir(fx.store.path().join(".tmp")).unwrap().count();
    assert_eq!(parts, 0);
    assert!(!journal_path(fx.store.path(), "t7").exists());
    assert_eq!(rc.state(), RunState::Cancelled);
    assert!(!fx.index.contains(&fx.plan.to_receive[2].sha256).unwrap());
}

#[tokio::test]
async fn integrity_error_is_never_retried() {
    let fx = fx();
    let mut t = Arc::try_unwrap(transport(&fx, &[])).ok().unwrap();
    let sha0 = fx.plan.to_receive[0].sha256.clone();
    let mut bad = fx.contents[0].clone();
    bad[5] ^= 1;
    t.data.insert(sha0, bad);
    let t = Arc::new(t);
    let log = Arc::new(Mutex::new(vec![]));
    let r = mk(&fx, "t8", &t, instant_cfg(5, log.clone()), false).unwrap().run(&quiet).await;
    assert!(matches!(r, Err(Error::Integrity { .. })), "{r:?}");
    assert_eq!(t.calls.load(Ordering::SeqCst), 1);
    assert!(log.lock().unwrap().is_empty());
    assert!(!fx.index.contains(&fx.plan.to_receive[0].sha256).unwrap());
}

#[tokio::test]
async fn single_active_transfer_per_id() {
    let fx = fx();
    let t = transport(&fx, &[]);
    let log = Arc::new(Mutex::new(vec![]));
    let a = mk(&fx, "t9", &t, instant_cfg(1, log.clone()), false).unwrap();
    assert!(matches!(mk(&fx, "t9", &t, instant_cfg(1, log.clone()), true), Err(Error::Invalid(_))));
    drop(a);
    assert!(mk(&fx, "t9", &t, instant_cfg(1, log), true).is_ok());
}

#[test]
fn orphan_journals_are_purged_after_n_days() {
    let dir = tempfile::tempdir().unwrap();
    let jd = journal_dir(dir.path());
    std::fs::create_dir_all(&jd).unwrap();
    let old = jd.join("vieux.json");
    let new = jd.join("recent.json");
    std::fs::write(&old, b"{}").unwrap();
    std::fs::write(&new, b"{}").unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(&old).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(30 * 24 * 3600)).unwrap();
    assert_eq!(purge_orphans(dir.path(), Duration::from_secs(7 * 24 * 3600)).unwrap(), 1);
    assert!(!old.exists() && new.exists());
}

fn assert_send<T: Send>(_: &T) {}

/// Le futur de `run` est `Send` (génériquement et pour les transports concrets) : il peut être
/// lancé par `tokio::spawn` sans `block_in_place`.
#[allow(dead_code)]
fn run_future_is_send<T: BlobTransport + 'static>(r: &ResumableReceive<T>) {
    let f = r.run(&|_| {});
    assert_send(&f);
}

#[allow(dead_code)]
fn run_future_is_send_concrete(
    r: &ResumableReceive<Flaky>,
    i: &ResumableReceive<crate::transfer::send::IrohTransport>,
) {
    assert_send(&r.run(&|_| {}));
    assert_send(&i.run(&|_| {}));
}
