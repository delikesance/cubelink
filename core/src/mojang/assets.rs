//! Tâche M4 : index d'assets Mojang et téléchargement des objets (sha1 + taille vérifiés,
//! écriture atomique, reprise, retry, annulation).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use serde::Deserialize;

use super::versions::{sha1_hex, AssetIndexRef};
use crate::types::{Error, Result};

pub const DEFAULT_RESOURCES_URL: &str = "https://resources.download.minecraft.net";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AssetIndex {
    pub objects: BTreeMap<String, AssetObject>,
    #[serde(default)]
    pub map_to_resources: bool,
    #[serde(default, rename = "virtual")]
    pub virtual_: bool,
}

/// Progression : objets traités (téléchargés ou déjà présents) et octets correspondants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetProgress {
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// Réglages du téléchargement. `cancel` passé à true => `Error::Cancelled`.
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub concurrency: usize,
    pub attempts: u32,
    pub retry_delay: Duration,
    pub cancel: Arc<AtomicBool>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            concurrency: 8,
            attempts: 3,
            retry_delay: Duration::from_millis(500),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn net(e: reqwest::Error) -> Error {
    crate::http::net_error(e)
}

/// Télécharge l'index, vérifie son sha1, le sauvegarde dans `<assets_dir>/indexes/<id>.json`.
pub async fn fetch_asset_index(index_ref: &AssetIndexRef, assets_dir: &Path) -> Result<AssetIndex> {
    if index_ref.id.contains(['/', '\\']) || index_ref.id.contains("..") {
        return Err(Error::Invalid(format!("identifiant d'index {}", index_ref.id)));
    }
    // Index déjà sur disque et conforme au sha1 attendu : aucun accès réseau (lancement plus rapide, et hors ligne).
    let cached = assets_dir.join("indexes").join(format!("{}.json", index_ref.id));
    if let Ok(bytes) = tokio::fs::read(&cached).await {
        if sha1_hex(&bytes).eq_ignore_ascii_case(&index_ref.sha1) {
            if let Ok(index) = serde_json::from_slice::<AssetIndex>(&bytes) {
                return Ok(index);
            }
        }
    }
    let resp = crate::http::client().get(&index_ref.url).send().await.map_err(net)?;
    if !resp.status().is_success() {
        return Err(Error::Network(format!("index d'assets {} : HTTP {}", index_ref.id, resp.status())));
    }
    let bytes = resp.bytes().await.map_err(net)?;
    let actual = sha1_hex(&bytes);
    if !actual.eq_ignore_ascii_case(&index_ref.sha1) {
        return Err(Error::Integrity { expected: index_ref.sha1.to_lowercase(), actual });
    }
    let index: AssetIndex = serde_json::from_slice(&bytes)
        .map_err(|e| Error::Network(format!("index d'assets {} invalide : {e}", index_ref.id)))?;
    let dir = assets_dir.join("indexes");
    tokio::fs::create_dir_all(&dir).await?;
    write_atomic(&dir.join(format!("{}.json", index_ref.id)), &bytes).await?;
    Ok(index)
}

async fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    tokio::fs::write(&part, bytes).await?;
    if let Err(e) = tokio::fs::rename(&part, dest).await {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e.into());
    }
    Ok(())
}

/// Télécharge tous les objets avec les réglages par défaut (hors concurrence).
pub async fn download_assets<F>(
    index: &AssetIndex,
    assets_dir: &Path,
    base_url: Option<&str>,
    progress: F,
    concurrency: usize,
) -> Result<()>
where
    F: Fn(AssetProgress) + Send + Sync,
{
    let options = DownloadOptions { concurrency, ..DownloadOptions::default() };
    download_assets_with(index, assets_dir, base_url, progress, &options).await
}

/// Version complète : annulation, tentatives et délai réglables.
pub async fn download_assets_with<F>(
    index: &AssetIndex,
    assets_dir: &Path,
    base_url: Option<&str>,
    progress: F,
    options: &DownloadOptions,
) -> Result<()>
where
    F: Fn(AssetProgress) + Send + Sync,
{
    download_assets_client(&crate::http::client(), index, assets_dir, base_url, progress, options).await
}

/// Cœur de [`download_assets_with`] avec un client fourni (les tests y injectent des délais courts).
async fn download_assets_client<F>(
    client: &reqwest::Client,
    index: &AssetIndex,
    assets_dir: &Path,
    base_url: Option<&str>,
    progress: F,
    options: &DownloadOptions,
) -> Result<()>
where
    F: Fn(AssetProgress) + Send + Sync,
{
    let base = base_url.unwrap_or(DEFAULT_RESOURCES_URL).trim_end_matches('/');

    // Dédoublonnage : plusieurs noms peuvent pointer vers le même objet.
    let mut seen = HashSet::new();
    let mut objects = Vec::new();
    for obj in index.objects.values() {
        let h = obj.hash.to_ascii_lowercase();
        if h.len() != 40 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Invalid(format!("hash d'asset {}", obj.hash)));
        }
        if seen.insert(h.clone()) {
            objects.push((h, obj.size));
        }
    }
    let files_total = objects.len();
    let bytes_total: u64 = objects.iter().map(|(_, s)| s).sum();
    let files_done = AtomicUsize::new(0);
    let bytes_done = AtomicU64::new(0);

    let mut results = stream::iter(objects)
        .map(|(hash, size)| async move {
            fetch_object(client, base, assets_dir, &hash, size, options).await?;
            Ok::<u64, Error>(size)
        })
        .buffer_unordered(options.concurrency.max(1));

    while let Some(r) = results.next().await {
        let size = r?;
        let f = files_done.fetch_add(1, Ordering::SeqCst) + 1;
        let b = bytes_done.fetch_add(size, Ordering::SeqCst) + size;
        progress(AssetProgress { files_done: f, files_total, bytes_done: b, bytes_total });
    }
    Ok(())
}

async fn fetch_object(
    client: &reqwest::Client,
    base: &str,
    assets_dir: &Path,
    hash: &str,
    size: u64,
    options: &DownloadOptions,
) -> Result<()> {
    let check_cancel = || {
        if options.cancel.load(Ordering::SeqCst) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    };
    check_cancel()?;
    let prefix = &hash[..2];
    let dest = assets_dir.join("objects").join(prefix).join(hash);

    // Déjà présent : sauté d'après la taille seule (écriture atomique à l'installation ; relire et hacher les milliers
    // d'objets à chaque lancement coûtait plusieurs secondes). Taille différente (tronqué, corrompu) : supprimé puis retéléchargé.
    if let Ok(meta) = tokio::fs::metadata(&dest).await {
        if meta.is_file() && meta.len() == size {
            return Ok(());
        }
        let _ = tokio::fs::remove_file(&dest).await;
    }
    tokio::fs::create_dir_all(assets_dir.join("objects").join(prefix)).await?;
    let url = format!("{base}/{prefix}/{hash}");

    let mut last = Error::Network(format!("{url} : aucune tentative"));
    for attempt in 0..options.attempts.max(1) {
        check_cancel()?;
        if attempt > 0 {
            tokio::time::sleep(options.retry_delay).await;
            check_cancel()?;
        }
        match try_download(client, &url).await {
            Ok(bytes) => {
                check_cancel()?;
                let actual = sha1_hex(&bytes);
                if actual != hash {
                    return Err(Error::Integrity { expected: hash.to_string(), actual });
                }
                if bytes.len() as u64 != size {
                    return Err(Error::Integrity {
                        expected: format!("{size} octets"),
                        actual: format!("{} octets", bytes.len()),
                    });
                }
                return write_atomic(&dest, &bytes).await;
            }
            Err(e @ Error::NotFound(_)) => return Err(e),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn try_download(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client.get(url).send().await.map_err(net)?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::NotFound(url.to_string()));
    }
    if !status.is_success() {
        return Err(Error::Network(format!("{url} : HTTP {status}")));
    }
    Ok(resp.bytes().await.map_err(net)?.to_vec())
}

#[cfg(test)]
mod tests;
