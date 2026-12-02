//! Téléchargement vérifié et installation du JRE (annulable).

use super::*;
use crate::types::{Error, Result};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Installe avec la sonde réelle.
pub async fn install<F>(
    package: &JrePackage,
    java_root: &Path,
    progress: F,
    cancel: Arc<AtomicBool>,
) -> Result<InstalledJava>
where
    F: Fn(u64, u64) + Send + Sync,
{
    install_with(package, java_root, progress, cancel, Arc::new(ProcessProbe)).await
}

/// Supprime un dossier à la sortie (échec ou annulation).
pub(super) struct Cleanup(Vec<PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for p in &self.0 {
            if p.is_dir() {
                let _ = std::fs::remove_dir_all(p);
            } else {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

pub(super) fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Installation avec sonde injectable. Idempotente : une installation valide est renvoyée telle quelle.
pub async fn install_with<F>(
    package: &JrePackage,
    java_root: &Path,
    progress: F,
    cancel: Arc<AtomicBool>,
    probe: Arc<dyn JavaProbe>,
) -> Result<InstalledJava>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let major = package.major;
    if !SUPPORTED_MAJORS.contains(&major) {
        return Err(Error::Invalid(format!("version Java {major} non supportée")));
    }
    let lower = package.filename.to_ascii_lowercase();
    let targz = lower.ends_with(".tar.gz") || lower.ends_with(".tgz");
    if !targz && !lower.ends_with(".zip") {
        return Err(Error::Invalid(format!("format d'archive inconnu : {}", package.filename)));
    }
    check(&cancel)?;

    let final_dir = java_root.join(format!("jre-{major}"));
    let final_exe = final_dir.join(java_exe_rel());
    if final_exe.is_file() {
        let p = probe.clone();
        let exe = final_exe.clone();
        let found =
            tokio::task::spawn_blocking(move || p.probe(&exe)).await.map_err(|e| Error::Other(e.to_string()))?;
        if found == Some(major) {
            return Ok(InstalledJava { home: final_dir, java_exe: final_exe, major });
        }
    }

    tokio::fs::create_dir_all(java_root).await?;
    let tag = std::process::id();
    let part = java_root.join(format!(".jre-{major}.{tag}.download"));
    let staging = java_root.join(format!(".jre-{major}.{tag}.staging"));
    let _guard = Cleanup(vec![part.clone(), staging.clone()]);
    let _ = tokio::fs::remove_dir_all(&staging).await;

    download(&crate::http::client(), package, &part, &progress, &cancel).await?;

    let (zip_path, stage, c2) = (part.clone(), staging.clone(), cancel.clone());
    let home_in_stage = tokio::task::spawn_blocking(move || {
        if targz {
            extract_tar_gz(&zip_path, &stage, &c2)
        } else {
            extract_zip(&zip_path, &stage, &c2)
        }
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))??;
    check(&cancel)?;

    let exe_in_stage = home_in_stage.join(java_exe_rel());
    if !exe_in_stage.is_file() {
        return Err(Error::Invalid(format!("{} absent de l'archive", java_exe_rel())));
    }

    // Remplace une installation invalide existante, puis renomme atomiquement.
    if final_dir.exists() {
        tokio::fs::remove_dir_all(&final_dir).await?;
    }
    tokio::fs::rename(&home_in_stage, &final_dir).await?;

    let p = probe;
    let exe = final_exe.clone();
    let found = tokio::task::spawn_blocking(move || p.probe(&exe)).await.map_err(|e| Error::Other(e.to_string()))?;
    if found != Some(major) {
        let _ = tokio::fs::remove_dir_all(&final_dir).await;
        return Err(Error::Invalid(format!(
            "`java -version` inattendu après installation (attendu {major}, obtenu {found:?})"
        )));
    }
    Ok(InstalledJava { home: final_dir, java_exe: final_exe, major })
}

/// Attend `fut`, mais rend `Error::Cancelled` dès que `cancel` est levé (le futur est abandonné : la connexion se ferme).
pub(super) async fn abortable<T>(cancel: &AtomicBool, fut: impl std::future::Future<Output = T>) -> Result<T> {
    check(cancel)?;
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return Ok(r),
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => check(cancel)?,
        }
    }
}

pub(super) async fn download<F>(
    client: &reqwest::Client,
    package: &JrePackage,
    part: &Path,
    progress: &F,
    cancel: &AtomicBool,
) -> Result<()>
where
    F: Fn(u64, u64) + Send + Sync,
{
    if package.size > MAX_DOWNLOAD_BYTES {
        return Err(Error::Invalid(format!("taille annoncée excessive : {}", package.size)));
    }
    let resp = abortable(cancel, client.get(&package.url).send()).await?.map_err(net)?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::NotFound(package.url.clone()));
    }
    if !status.is_success() {
        return Err(Error::Network(format!("{} : HTTP {status}", package.url)));
    }
    let mut file = tokio::fs::File::create(part).await?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let mut stream = resp.bytes_stream();
    // Un corps qui ne vient plus ne retient pas l'annulation : on la surveille aussi pendant l'attente du morceau.
    while let Some(chunk) = abortable(cancel, stream.next()).await? {
        check(cancel)?;
        let chunk = chunk.map_err(net)?;
        done += chunk.len() as u64;
        if done > package.size.max(1) {
            return Err(Error::Integrity {
                expected: format!("{} octets", package.size),
                actual: format!(">{} octets", package.size),
            });
        }
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await?;
        progress(done, package.size);
    }
    tokio::io::AsyncWriteExt::flush(&mut file).await?;
    drop(file);
    check(cancel)?;
    if done != package.size {
        return Err(Error::Integrity {
            expected: format!("{} octets", package.size),
            actual: format!("{done} octets"),
        });
    }
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&package.sha256) {
        return Err(Error::Integrity { expected: package.sha256.to_ascii_lowercase(), actual });
    }
    Ok(())
}
