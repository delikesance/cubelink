//! Vérification de la présence d'une nouvelle version, au démarrage et à intervalle régulier.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

use super::failure::friendly;
use super::package::{packaged_message, purge_cache, RELEASE_URL};
use super::state::{
    after_failure, after_no_update, disabled_phase, now_secs, offer_found, UpdateCtl, UpdatePhase, UpdateState,
};
use crate::state::lock;

pub(super) const FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);

pub(super) const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Cherche une mise à jour ; si elle existe, la propose (`available`) sans la télécharger. `manual` : une erreur
/// réseau est alors montrée à l'utilisateur (sinon on reste silencieux).
pub(super) async fn check(app: &AppHandle, ctl: &Arc<UpdateCtl>, manual: bool) -> UpdateState {
    if ctl.disabled {
        return ctl.set(app, |s| s.phase = disabled_phase(ctl.store));
    }
    // Déjà en cours : rien à refaire. En phase `ready` on revérifie (une version plus récente peut être sortie).
    if matches!(ctl.snapshot().phase, UpdatePhase::Checking | UpdatePhase::Downloading) {
        return ctl.snapshot();
    }
    if ctl.busy.swap(true, Ordering::SeqCst) {
        return ctl.snapshot();
    }
    // En `ready` on ne touche pas à la phase pendant la requête (sinon le bouton « Redémarrer et installer » clignote)
    // et un contrôle sans résultat ou en échec laisse la mise à jour prête intacte.
    let prev = ctl.snapshot();
    let was_ready = prev.phase == UpdatePhase::Ready;
    // Une version déjà proposée ou prête reste affichée pendant la requête (la bannière ne clignote pas).
    if !matches!(prev.phase, UpdatePhase::Ready | UpdatePhase::Available) {
        ctl.set(app, |s| {
            s.phase = UpdatePhase::Checking;
            s.message = None;
        });
    }
    let found = match app.updater() {
        Ok(u) => u.check().await.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    match found {
        Ok(Some(update)) => {
            let (version, notes) = (update.version.clone(), update.body.clone());
            if was_ready {
                // Le paquet prêt (téléchargé avec l'accord du joueur) est gardé : la version plus récente sera proposée
                // après son installation, jamais téléchargée d'office ni à sa place.
                ctl.busy.store(false, Ordering::SeqCst);
                let snap = ctl.snapshot();
                return if snap.phase == UpdatePhase::Ready {
                    ctl.set(app, |s| s.last_checked = Some(now_secs()))
                } else {
                    snap
                };
            }
            if let Some(p) = ctl.packaged {
                ctl.busy.store(false, Ordering::SeqCst);
                return ctl.set(app, |s| {
                    s.phase = UpdatePhase::AvailableManual;
                    s.version = Some(version);
                    s.notes = notes;
                    s.message = Some(packaged_message(p));
                    s.url = Some(RELEASE_URL.into());
                    s.last_checked = Some(now_secs());
                });
            }
            *lock(&ctl.update) = Some(update);
            ctl.busy.store(false, Ordering::SeqCst);
            ctl.set(app, |s| offer_found(s, version, notes, now_secs()))
        }
        Ok(None) if was_ready => {
            ctl.busy.store(false, Ordering::SeqCst);
            // La mise à jour prête reste intacte (phase inchangée) ; seule la date du contrôle avance.
            ctl.set(app, |s| s.last_checked = Some(now_secs()))
        }
        Ok(None) => {
            ctl.busy.store(false, Ordering::SeqCst);
            ctl.set(app, |s| after_no_update(s, now_secs()))
        }
        Err(e) => {
            tracing::warn!("mise à jour : vérification impossible : {e}");
            ctl.busy.store(false, Ordering::SeqCst);
            if was_ready {
                return ctl.snapshot();
            }
            let msg = friendly(&e);
            ctl.set(app, |s| after_failure(s, &prev, manual, msg))
        }
    }
}

/// Lance la vérification périodique (à appeler une fois au démarrage, hors mode test).
pub fn start_background_checks(app: &AppHandle, ctl: Arc<UpdateCtl>) {
    if ctl.disabled {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        purge_cache(&ctl.cache_dir, None);
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        loop {
            check(&app, &ctl, false).await;
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}
