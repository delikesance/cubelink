//! Téléchargement vérifié vers le magasin adressé par contenu.

use super::*;
use crate::providers::modrinth_api::VersionFile;
use crate::store::index::{object_rel_path, StoreIndex};
use crate::types::{Error, Result};
use futures_util::StreamExt;
use sha2::{Digest, Sha256, Sha512};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Télécharge `file` dans le magasin (ou le retrouve dans le cache sans réseau).
pub async fn fetch_into_store(
    file: &VersionFile,
    store_root: &Path,
    index: &StoreIndex,
    opts: &DlOptions,
) -> Result<StoredObject> {
    if file.hashes.sha512.is_empty() && file.hashes.sha1.is_empty() {
        return Err(Error::Invalid("aucun hash Modrinth à vérifier".into()));
    }
    check_cancel(opts)?;
    if let Some(o) = cached(file, store_root, index)? {
        return Ok(o);
    }
    let tmp_dir = store_root.join(".tmp");
    tokio::fs::create_dir_all(&tmp_dir).await?;
    let client = shared_client().clone();
    let attempts = opts.attempts.max(1);
    let mut last = Error::Network("aucune tentative".into());
    for attempt in 0..attempts {
        check_cancel(opts)?;
        if attempt > 0 {
            tokio::time::sleep(opts.retry_delay).await;
            check_cancel(opts)?;
        }
        let tmp = tmp_dir.join(format!("{}.part", uuid::Uuid::new_v4()));
        let res = download_once(&client, &file.url, file.size, &tmp, opts, None).await;
        match res {
            Ok(d) => {
                let r = finalize(file, store_root, index, &tmp, d);
                let _ = tokio::fs::remove_file(&tmp).await;
                return r;
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                match e {
                    Error::Network(ref m) if !m.starts_with("HTTP 4") => last = e,
                    other => return Err(other),
                }
            }
        }
    }
    Err(last)
}

pub(super) fn check_cancel(opts: &DlOptions) -> Result<()> {
    if opts.cancel.load(Ordering::SeqCst) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Digests {
    sha1: String,
    pub(super) sha256: String,
    sha512: String,
    pub(super) size: u64,
}

/// Rend `Err(Cancelled)` dès que le drapeau d'annulation passe à vrai (sondé toutes les 100 ms).
pub(super) async fn wait_cancel(opts: &DlOptions) -> Error {
    while !opts.cancel.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Error::Cancelled
}

/// Attend `fut` mais rend la main aussitôt si l'utilisateur annule : un flux muet ne bloque plus Annuler.
pub(super) async fn or_cancel<T>(opts: &DlOptions, fut: impl std::future::Future<Output = T>) -> Result<T> {
    tokio::select! {
        biased;
        e = wait_cancel(opts) => Err(e),
        v = fut => Ok(v),
    }
}

pub(super) async fn download_once(
    client: &reqwest::Client,
    url: &str,
    size_hint: u64,
    tmp: &Path,
    opts: &DlOptions,
    max_bytes: Option<u64>,
) -> Result<Digests> {
    let resp = or_cancel(opts, client.get(url).send()).await?.map_err(net)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Network(format!("HTTP {} pour {}", status.as_u16(), url)));
    }
    if let (Some(max), Some(len)) = (max_bytes, resp.content_length()) {
        if len > max {
            return Err(Error::Invalid(format!("fichier trop gros ({len} octets, maximum {max})")));
        }
    }
    let total = if size_hint > 0 { size_hint } else { resp.content_length().unwrap_or(0) };
    let mut out = tokio::fs::File::create(tmp).await?;
    let (mut s1, mut s256, mut s512) = (Sha1::new(), Sha256::new(), Sha512::new());
    let mut size = 0u64;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = or_cancel(opts, stream.next()).await? {
        check_cancel(opts)?;
        let chunk = chunk.map_err(net)?;
        s1.update(&chunk);
        s256.update(&chunk);
        s512.update(&chunk);
        out.write_all(&chunk).await?;
        size += chunk.len() as u64;
        if max_bytes.is_some_and(|m| size > m) {
            return Err(Error::Invalid(format!("fichier trop gros (plus de {} octets)", max_bytes.unwrap_or(0))));
        }
        if let Some(p) = &opts.progress {
            p(size, total);
        }
    }
    out.flush().await?;
    drop(out);
    check_cancel(opts)?;
    Ok(Digests { sha1: s1.finish(), sha256: hex::encode(s256.finalize()), sha512: hex::encode(s512.finalize()), size })
}

pub(super) fn finalize(
    file: &VersionFile,
    store_root: &Path,
    index: &StoreIndex,
    tmp: &Path,
    d: Digests,
) -> Result<StoredObject> {
    if file.size > 0 && file.size != d.size {
        return Err(Error::Integrity {
            expected: format!("{} octets", file.size),
            actual: format!("{} octets", d.size),
        });
    }
    let (exp, act) = if !file.hashes.sha512.is_empty() {
        (file.hashes.sha512.to_ascii_lowercase(), d.sha512.clone())
    } else {
        (file.hashes.sha1.to_ascii_lowercase(), d.sha1.clone())
    };
    if exp != act {
        return Err(Error::Integrity { expected: exp, actual: act });
    }
    let rel = object_rel_path(&d.sha256)?;
    let dest = store_root.join(&rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Téléchargement concurrent du même hash : si la destination existe déjà, c'est le même contenu.
    if !dest.exists() {
        if let Err(e) = std::fs::rename(tmp, &dest) {
            if !dest.exists() {
                return Err(e.into());
            }
        }
    }
    index.insert(&d.sha256, &rel, d.size)?;
    add_aliases(store_root, &alias_keys(file), &d.sha256)?;
    Ok(StoredObject { sha256: d.sha256, rel_path: rel, size: d.size, from_cache: false })
}

/// Télécharge `url` SANS valeur de hash attendue (ex. CurseForge sans clé API) : calcule les
/// empreintes pendant le flux et place l'objet dans le magasin sous son sha256. Aucune
/// vérification d'intégrité contre une référence : l'appelant doit avoir validé l'URL (HTTPS, hôte).
/// Le client ne suit aucune redirection. `max_bytes` borne la taille du fichier.
pub async fn fetch_into_store_unverified(
    url: &str,
    max_bytes: u64,
    store_root: &Path,
    index: &StoreIndex,
    opts: &DlOptions,
) -> Result<StoredObject> {
    check_cancel(opts)?;
    let tmp_dir = store_root.join(".tmp");
    tokio::fs::create_dir_all(&tmp_dir).await?;
    let client = shared_client_no_redirect().clone();
    let attempts = opts.attempts.max(1);
    let mut last = Error::Network("aucune tentative".into());
    for attempt in 0..attempts {
        check_cancel(opts)?;
        if attempt > 0 {
            tokio::time::sleep(opts.retry_delay).await;
            check_cancel(opts)?;
        }
        let tmp = tmp_dir.join(format!("{}.part", uuid::Uuid::new_v4()));
        let res = download_once(&client, url, 0, &tmp, opts, Some(max_bytes)).await;
        match res {
            Ok(d) => {
                let r = place_object(store_root, index, &tmp, &d);
                let _ = tokio::fs::remove_file(&tmp).await;
                return r;
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                match e {
                    Error::Network(ref m) if !m.starts_with("HTTP 4") => last = e,
                    other => return Err(other),
                }
            }
        }
    }
    Err(last)
}
