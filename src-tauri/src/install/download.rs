//! Téléchargements : client HTTP, écriture atomique, vérification d'empreinte, annulation.

use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use core_lib::mojang::versions::sha1_hex;
use core_lib::types::{Error, Result};

pub(super) fn http() -> Result<reqwest::Client> {
    core_lib::http::builder()
        .user_agent(concat!("Cubelink/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(core_lib::http::net_error)
}

pub(super) async fn get_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    if !url.starts_with("https://") && !crate::test_hooks::http_allowed(url) {
        return Err(Error::Invalid("téléchargement refusé : seul https est accepté".into()));
    }
    fetch_bytes(client, url).await
}

pub(super) async fn fetch_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client.get(url).send().await.map_err(core_lib::http::net_error)?;
    if !resp.status().is_success() {
        return Err(Error::Network(format!("réponse HTTP {}", resp.status().as_u16())));
    }
    let b = resp.bytes().await.map_err(core_lib::http::net_error)?;
    Ok(b.to_vec())
}

/// Intervalle de lecture du drapeau d'annulation pendant une requête réseau.
pub(super) const CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(100);

pub(super) fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Attend `fut`, mais rend `Error::Cancelled` dès que `cancel` est levé (le futur est abandonné : la connexion se ferme).
/// Réservé aux étapes réseau dont l'abandon est sans danger (écritures atomiques) : jamais autour d'un `spawn_blocking`.
pub(crate) async fn cancellable<T>(cancel: &AtomicBool, fut: impl Future<Output = Result<T>>) -> Result<T> {
    check_cancel(cancel)?;
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return r,
            _ = tokio::time::sleep(CANCEL_POLL) => check_cancel(cancel)?,
        }
    }
}

pub(super) fn valid_on_disk(dest: &Path, size: Option<u64>) -> bool {
    std::fs::metadata(dest).map(|m| m.is_file() && m.len() > 0 && size.is_none_or(|s| s == m.len())).unwrap_or(false)
}

pub(super) async fn write_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = dest.with_extension("part");
    tokio::fs::write(&tmp, data).await?;
    tokio::fs::rename(&tmp, dest).await?;
    Ok(())
}

/// Télécharge `url` vers `dest` si absent ou de taille inattendue ; vérifie sha1 et taille.
pub(super) async fn download_verified(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    sha1: Option<&str>,
    size: Option<u64>,
) -> Result<()> {
    if valid_on_disk(dest, size) {
        return Ok(());
    }
    let data = get_bytes(client, url).await?;
    if let Some(s) = size {
        if s != data.len() as u64 {
            return Err(Error::Integrity { expected: format!("{s} octets"), actual: format!("{} octets", data.len()) });
        }
    }
    if let Some(expected) = sha1 {
        let actual = sha1_hex(&data);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(Error::Integrity { expected: expected.to_lowercase(), actual });
        }
    }
    write_atomic(dest, &data).await
}
