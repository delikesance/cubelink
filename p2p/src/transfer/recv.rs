//! Tâche N12 : côté invité du transfert. Reçoit les fichiers de `plan.to_receive` par un
//! `BlobTransport`, VÉRIFIE sha256 et taille du manifeste, puis installe atomiquement dans le magasin.
//! Un fichier altéré n'est jamais inséré dans le cache (supprimé, `Error::Integrity`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use core_lib::store::hash::verify_file;
use core_lib::store::index::{object_rel_path, StoreIndex};
use core_lib::types::{Error, ManifestFile, Result, TransferPhase, TransferProgress};
use futures_util::stream::{self, StreamExt};

use super::plan::Plan;
use super::send::{BlobTransport, FetchRequest};

/// Options de réception.
#[derive(Debug, Clone)]
pub struct RecvOptions {
    /// Transferts de fichiers simultanés (au moins 1).
    pub concurrency: usize,
    /// Taille maximale d'un fichier.
    pub max_file_bytes: u64,
    /// Taille totale maximale à recevoir.
    pub max_total_bytes: u64,
    /// Point d'extension N13 (resume.rs) : contenus déjà reçus à ne pas redemander.
    pub skip_sha256: HashSet<String>,
}

impl Default for RecvOptions {
    fn default() -> Self {
        Self {
            concurrency: 4,
            max_file_bytes: 2 * 1024 * 1024 * 1024,
            max_total_bytes: super::plan::DEFAULT_MAX_TOTAL_BYTES,
            skip_sha256: HashSet::new(),
        }
    }
}

/// Bilan d'une réception réussie.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecvSummary {
    pub files: u32,
    pub bytes: u64,
}

/// Supprime le fichier temporaire sauf s'il a été installé.
struct TempGuard(Option<PathBuf>);

impl TempGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

struct Shared<'a> {
    start: Instant,
    bytes: AtomicU64,
    files: AtomicU64,
    files_total: u32,
    bytes_total: u64,
    progress: &'a (dyn Fn(TransferProgress) + Send + Sync),
}

impl Shared<'_> {
    fn emit(&self, phase: TransferPhase, error: Option<String>) {
        let bytes = self.bytes.load(Ordering::Relaxed);
        let secs = self.start.elapsed().as_secs_f64();
        let speed = if secs > 0.0 { (bytes as f64 / secs) as u64 } else { 0 };
        (self.progress)(TransferProgress {
            phase,
            files_done: self.files.load(Ordering::Relaxed) as u32,
            files_total: self.files_total,
            bytes_done: bytes,
            bytes_total: self.bytes_total,
            speed_bps: speed,
            error,
        });
    }
}

/// Le sha1 annoncé par l'hôte est une revendication : si présent, il doit correspondre au contenu reçu (sinon un
/// hôte pourrait faire passer un jar quelconque pour un mod connu de Modrinth ou de CurseForge). L'empreinte
/// CurseForge n'est qu'une clé de recherche : la reconnaissance exige aussi ce sha1 (`unknown_mods`).
pub(crate) fn verify_claims(path: &Path, f: &ManifestFile) -> Result<()> {
    match f.sha1.as_deref() {
        Some(h) => core_lib::unknown_mods::verify_sha1_file(path, h),
        None => Ok(()),
    }
}

/// Reçoit tous les fichiers de `plan.to_receive` depuis `peer`.
#[allow(clippy::too_many_arguments)]
pub async fn receive_plan<T: BlobTransport>(
    plan: &Plan,
    peer: &str,
    transport: &T,
    store_root: &Path,
    index: &StoreIndex,
    opts: &RecvOptions,
    progress: &(dyn Fn(TransferProgress) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<RecvSummary> {
    let todo: Vec<&ManifestFile> = plan.to_receive.iter().filter(|f| !opts.skip_sha256.contains(&f.sha256)).collect();
    let bytes_total: u64 = todo.iter().map(|f| f.size).sum();
    let shared = Shared {
        start: Instant::now(),
        bytes: AtomicU64::new(0),
        files: AtomicU64::new(0),
        files_total: todo.len() as u32,
        bytes_total,
        progress,
    };
    let result = run(&todo, peer, transport, store_root, index, opts, &shared, cancel).await;
    match &result {
        Ok(_) => shared.emit(TransferPhase::Done, None),
        Err(Error::Cancelled) => shared.emit(TransferPhase::Paused, None),
        Err(e) => shared.emit(TransferPhase::Failed, Some(e.to_string())),
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run<T: BlobTransport>(
    todo: &[&ManifestFile],
    peer: &str,
    transport: &T,
    store_root: &Path,
    index: &StoreIndex,
    opts: &RecvOptions,
    shared: &Shared<'_>,
    cancel: &AtomicBool,
) -> Result<RecvSummary> {
    if let Some(f) = todo.iter().find(|f| f.size > opts.max_file_bytes) {
        return Err(Error::Invalid(format!(
            "fichier trop volumineux : {:?} ({} octets, maximum {})",
            f.path, f.size, opts.max_file_bytes
        )));
    }
    if shared.bytes_total > opts.max_total_bytes {
        return Err(Error::Invalid(format!(
            "transfert trop volumineux : {} octets (maximum {})",
            shared.bytes_total, opts.max_total_bytes
        )));
    }
    let tmp_dir = store_root.join(".tmp");
    tokio::fs::create_dir_all(&tmp_dir).await?;
    shared.emit(TransferPhase::Preparing, None);

    let mut results = stream::iter(todo.iter().copied())
        .map(|f| receive_one(f, peer, transport, store_root, &tmp_dir, index, shared, cancel))
        .buffer_unordered(opts.concurrency.max(1));
    let mut summary = RecvSummary::default();
    while let Some(r) = results.next().await {
        let size = r?;
        summary.files += 1;
        summary.bytes += size;
    }
    Ok(summary)
}

#[allow(clippy::too_many_arguments)]
async fn receive_one<T: BlobTransport>(
    f: &ManifestFile,
    peer: &str,
    transport: &T,
    store_root: &Path,
    tmp_dir: &Path,
    index: &StoreIndex,
    shared: &Shared<'_>,
    cancel: &AtomicBool,
) -> Result<u64> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let rel = object_rel_path(&f.sha256)?;
    let tmp = tmp_dir.join(format!("{}.{:016x}.part", f.sha256, rand::random::<u64>()));
    let mut guard = TempGuard(Some(tmp.clone()));

    let req = FetchRequest { sha256: f.sha256.clone(), size: f.size, dest: tmp.clone(), resume_from: 0 };
    let on_bytes = |n: u64| {
        shared.bytes.fetch_add(n, Ordering::Relaxed);
        shared.emit(TransferPhase::Receiving, None);
    };
    let before = shared.bytes.load(Ordering::Relaxed);
    transport.fetch(peer, &req, &on_bytes, cancel).await?;
    // Le transport peut avoir compté des octets d'un fichier finalement rejeté : on les retire.
    let counted = shared.bytes.load(Ordering::Relaxed).saturating_sub(before);

    let reject = |e: Error| {
        shared.bytes.fetch_sub(counted.min(shared.bytes.load(Ordering::Relaxed)), Ordering::Relaxed);
        e
    };

    // Vérifications : taille PUIS sha256 du manifeste.
    let actual_size = tokio::fs::metadata(&tmp).await?.len();
    if actual_size != f.size {
        return Err(reject(Error::Integrity {
            expected: format!("{} octets", f.size),
            actual: format!("{actual_size} octets"),
        }));
    }
    shared.emit(TransferPhase::Verifying, None);
    let (vtmp, vf) = (tmp.clone(), f.clone());
    tokio::task::spawn_blocking(move || verify_file(&vtmp, &vf.sha256).and_then(|()| verify_claims(&vtmp, &vf)))
        .await
        .map_err(|e| Error::Other(format!("vérification : {e}")))?
        .map_err(reject)?;

    // Installation atomique puis enregistrement dans l'index.
    let dest = store_root.join(&rel);
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::rename(&tmp, &dest).await?;
    guard.disarm();
    index.insert(&f.sha256, &rel, f.size)?;
    shared.files.fetch_add(1, Ordering::Relaxed);
    shared.emit(TransferPhase::Receiving, None);
    Ok(f.size)
}

#[cfg(test)]
mod tests;
