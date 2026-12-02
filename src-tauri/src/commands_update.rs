//! Mise à jour automatique du launcher (tauri-plugin-updater, GitHub Releases).
//!
//! Au démarrage (après quelques secondes) puis toutes les 6 h, on cherche une version plus récente ; si elle existe,
//! l'état passe à `available` et RIEN n'est téléchargé : seul un clic de l'utilisateur (`update_download`) lance le
//! téléchargement, puis l'état passe à `ready` (« Redémarrer et installer »). Le bouton « Chercher une mise à jour »
//! (`update_check`) vérifie à la demande, sans télécharger non plus.
//! Le paquet téléchargé est écrit dans le dossier de cache (pas gardé en RAM : l'app reste des jours dans la zone de
//! notification) et relu à l'installation, où `Update::install` revérifie sa signature. En phase `ready`, les contrôles
//! continuent mais ne touchent jamais au paquet prêt : une version plus récente sera proposée après son installation.
//! L'installation est refusée tant qu'une partie, un téléchargement de monde ou un partage est en cours ; un serveur de
//! groupe actif est arrêté proprement (monde publié, bail relâché) juste avant. État publié par `update://state`, relu par `update_state`.

mod blocker;
mod check;
mod download;
mod failure;
mod package;
mod state;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use crate::state::{lock, AppState};

use blocker::InstallingGuard;
use check::check;
pub use check::start_background_checks;
use download::download;
use package::{appimage_writable, install_failed_message};
pub use package::{install_kind, InstallKind, Packager};
use state::may_start_download;
pub use state::{UpdateCtl, UpdatePhase, UpdateState};

/// État de la mise à jour automatique du launcher.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn update_state(ctl: State<'_, Arc<UpdateCtl>>) -> UpdateState {
    ctl.snapshot()
}

/// Vérifie s'il existe une mise à jour ; si oui, la propose (phase `available`) sans rien télécharger.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn update_check(app: AppHandle, ctl: State<'_, Arc<UpdateCtl>>) -> Result<UpdateState, String> {
    Ok(check(&app, ctl.inner(), true).await)
}

/// Télécharge la mise à jour proposée, à la demande de l'utilisateur (phase `available` seulement ; sinon refus).
/// Rend l'état `downloading` ; la suite (`ready` ou `error`) arrive par `update://state`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn update_download(app: AppHandle, ctl: State<'_, Arc<UpdateCtl>>) -> Result<UpdateState, String> {
    if !may_start_download(ctl.snapshot().phase) || lock(&ctl.update).is_none() {
        return Err("Aucune mise à jour à télécharger : cherche d'abord une mise à jour.".into());
    }
    if ctl.busy.swap(true, Ordering::SeqCst) {
        return Err("Une recherche ou un téléchargement est déjà en cours.".into());
    }
    let s = ctl.set(&app, |s| s.phase = UpdatePhase::Downloading);
    let (app2, ctl2) = (app.clone(), ctl.inner().clone());
    tauri::async_runtime::spawn(async move {
        download(&app2, &ctl2).await;
        ctl2.busy.store(false, Ordering::SeqCst);
    });
    Ok(s)
}

/// Redémarre et installe la mise à jour téléchargée. Refusé si une partie, un téléchargement de monde ou un partage est en
/// cours ; arrête proprement les serveurs de groupe actifs avant le redémarrage.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn update_install(
    app: AppHandle,
    ctl: State<'_, Arc<UpdateCtl>>,
    st: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    if lock(&ctl.update).is_none() || lock(&ctl.pkg).is_none() {
        return Err("Aucune mise à jour prête à installer.".into());
    }
    if ctl.installing.swap(true, Ordering::SeqCst) {
        return Err("L'installation est déjà en cours.".into());
    }
    let _installing = InstallingGuard(&ctl.installing);
    st.prepare_update_install().await?;
    let (Some(update), Some(path)) = (lock(&ctl.update).take(), lock(&ctl.pkg).take()) else {
        return Err("Aucune mise à jour prête à installer.".into());
    };
    let read_path = path.clone();
    let bytes = match tauri::async_runtime::spawn_blocking(move || std::fs::read(read_path)).await {
        Ok(Ok(b)) => b,
        other => {
            eprintln!("[Cubelink] mise à jour : paquet en cache illisible : {other:?}");
            // Le cache a été vidé (nettoyeur de disque…) : on repart de zéro et on relance une recherche.
            ctl.set(&app, |s| {
                s.phase = UpdatePhase::Idle;
                s.version = None;
                s.notes = None;
                s.downloaded = 0;
                s.total = None;
                s.message = None;
            });
            let (app2, ctl2) = (app.clone(), ctl.inner().clone());
            tauri::async_runtime::spawn(async move {
                check(&app2, &ctl2, false).await;
            });
            return Err("Le paquet téléchargé a disparu : télécharge de nouveau la mise à jour.".into());
        }
    };
    if let Err(e) = update.install(&bytes) {
        tracing::warn!("mise à jour : installation impossible : {e}");
        // On garde la mise à jour pour pouvoir réessayer.
        *lock(&ctl.update) = Some(update);
        *lock(&ctl.pkg) = Some(path);
        return Err(install_failed_message(cfg!(target_os = "linux")));
    }
    // Windows : l'installeur a déjà fermé l'app (le cache est purgé au démarrage suivant) ; ailleurs on nettoie ici.
    drop(bytes);
    let _ = std::fs::remove_file(&path);
    // Windows : l'installeur ferme déjà l'application ; ailleurs on relance sur la nouvelle version.
    app.restart();
}

/// Pour `lib.rs` : enregistre l'état et démarre les vérifications.
pub fn setup(app: &tauri::App, test_mode: bool) {
    // Version de l'application (tauri.conf.json, fixée par la CI à chaque release), celle que compare l'updater.
    // MSIX (Store) : le Store gère les mises à jour. Linux non-AppImage / lecture seule (Nix) : vérification seule.
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let appimage = std::env::var("APPIMAGE").ok();
    let writable = appimage.as_deref().is_some_and(appimage_writable);
    let kind = install_kind(cfg!(target_os = "linux"), appimage.as_deref(), &exe, writable);
    let packaged = if let InstallKind::Packaged(p) = kind { Some(p) } else { None };
    let cache_dir = app.path().app_cache_dir().unwrap_or_else(|_| std::env::temp_dir()).join("update");
    let ctl = Arc::new(UpdateCtl::new(
        app.package_info().version.to_string(),
        test_mode,
        kind == InstallKind::Store,
        packaged,
        cache_dir,
    ));
    app.manage(ctl.clone());
    start_background_checks(app.handle(), ctl);
}

#[cfg(test)]
mod tests;
