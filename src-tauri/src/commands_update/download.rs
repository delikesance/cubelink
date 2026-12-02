//! Téléchargement du paquet de mise à jour.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::AppHandle;

use super::failure::friendly;
use super::package::{purge_cache, store_package};
use super::state::{after_download_failure, UpdateCtl, UpdatePhase};
use crate::state::lock;

pub(super) const PROGRESS_EVERY: Duration = Duration::from_millis(250);

pub(super) async fn download(app: &AppHandle, ctl: &Arc<UpdateCtl>) {
    let Some(update) = lock(&ctl.update).take() else { return };
    // Anciens paquets orphelins (version remplacée, plantage en cours d'écriture) : on repart d'un cache vide.
    purge_cache(&ctl.cache_dir, None);
    ctl.set(app, |s| s.phase = UpdatePhase::Downloading);
    let mut done: u64 = 0;
    let mut last_emit = Instant::now();
    let (a2, c2) = (app.clone(), ctl.clone());
    let res = update
        .download(
            move |chunk, total| {
                done += chunk as u64;
                if last_emit.elapsed() >= PROGRESS_EVERY {
                    last_emit = Instant::now();
                    c2.set(&a2, |s| {
                        s.downloaded = done;
                        s.total = total;
                    });
                }
            },
            || {},
        )
        .await;
    match res {
        Ok(bytes) => {
            let n = bytes.len() as u64;
            // Les octets partent sur disque puis sont libérés : rien ne reste en RAM pendant que le paquet attend.
            let (dir, version) = (ctl.cache_dir.clone(), update.version.clone());
            let stored = tauri::async_runtime::spawn_blocking(move || store_package(&dir, &version, &bytes)).await;
            match stored {
                Ok(Ok(path)) => {
                    *lock(&ctl.pkg) = Some(path);
                    *lock(&ctl.update) = Some(update);
                    ctl.set(app, |s| {
                        s.phase = UpdatePhase::Ready;
                        s.downloaded = n;
                        s.total = Some(n);
                    });
                }
                other => {
                    let why = match other {
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                        Ok(Ok(_)) => unreachable!(),
                    };
                    eprintln!("[Cubelink] mise à jour : écriture du paquet impossible : {why}");
                    purge_cache(&ctl.cache_dir, None);
                    ctl.set(app, |s| {
                        s.phase = UpdatePhase::Error;
                        s.message = Some(
                            "Impossible d'enregistrer la mise à jour sur le disque (espace insuffisant ?).".into(),
                        );
                    });
                }
            }
        }
        Err(e) => {
            tracing::warn!("mise à jour : téléchargement impossible : {e}");
            let msg = friendly(&e);
            *lock(&ctl.update) = Some(update);
            ctl.set(app, |s| after_download_failure(s, msg));
        }
    }
}
