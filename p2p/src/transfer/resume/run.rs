//! Exécution d'une réception reprenable : tentatives, reprise des partiels et téléchargement fichier par fichier.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use core_lib::store::hash::verify_file;
use core_lib::store::index::object_rel_path;
use core_lib::types::{Error, ManifestFile, Result, TransferPhase, TransferProgress};
use futures_util::stream::{FuturesUnordered, StreamExt};

use super::journal::{journal_path, part_path, prefix_hash, verify_and_truncate, DoneEntry, Partial};
use super::receive::{ResumableReceive, Shared};
use super::RunState;
use crate::transfer::lock;
use crate::transfer::recv::RecvSummary;
use crate::transfer::send::{BlobTransport, FetchRequest};

impl<T: BlobTransport> ResumableReceive<T> {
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

    pub(super) async fn wait_if_paused(
        &self,
        sh: &Shared,
        progress: &(dyn Fn(TransferProgress) + Send + Sync),
    ) -> Result<()> {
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

    pub(super) async fn drive(
        &self,
        sh: &Shared,
        progress: &(dyn Fn(TransferProgress) + Send + Sync),
    ) -> Result<RecvSummary> {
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

    pub(super) async fn attempt(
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
    pub(super) async fn prepare_partial(&self, f: &ManifestFile) -> Result<u64> {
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

    pub(super) async fn fetch_one(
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
            verify_file(&vp, &vf.sha256).and_then(|()| crate::transfer::recv::verify_claims(&vp, &vf))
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
    pub(super) async fn checkpoint(&self, remaining: &[ManifestFile]) {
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

    pub(super) fn cleanup_all(&self) {
        for f in &self.plan.to_receive {
            let _ = std::fs::remove_file(part_path(&self.store_root, &f.sha256));
        }
        let _ = std::fs::remove_file(journal_path(&self.store_root, &self.id));
    }
}
