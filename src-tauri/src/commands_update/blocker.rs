//! Ce qui interdit l'installation (partie en cours, transferts) et préparation avant redémarrage.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::state::{lock, AppState};

/// Libère `installing` à la sortie de `update_install` (succès ou refus).
pub(super) struct InstallingGuard<'a>(pub(super) &'a AtomicBool);

impl Drop for InstallingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl AppState {
    /// Ce qui interdit d'installer maintenant (message affichable), `None` si rien ne s'y oppose. Un partage lié à un serveur
    /// de groupe actif ne compte pas : il est fermé avec le serveur par `hearth_stop_all`.
    pub fn update_blocker(&self) -> Option<&'static str> {
        if lock(&self.game).is_some() {
            return Some("Une partie est en cours : ferme Minecraft avant d'installer la mise à jour.");
        }
        if self.hearth.any_launching() {
            return Some("Une partie est en cours de lancement : attends qu'elle soit ouverte, puis ferme-la avant d'installer la mise à jour.");
        }
        if lock(&self.join).is_some() {
            return Some("Un téléchargement de monde est en cours : attends sa fin ou annule-le avant d'installer la mise à jour.");
        }
        if self.hearth.active_groups().is_empty() && self.host_state().is_some() {
            return Some("Tu partages ta partie : arrête le partage avant d'installer la mise à jour.");
        }
        None
    }

    /// Avant `update.install` (sous Windows l'installeur ferme le processus) : refuse si `update_blocker`, puis arrête
    /// proprement les serveurs de groupe actifs (monde publié, bail relâché, partage fermé), comme « Quitter ».
    pub async fn prepare_update_install(self: &Arc<Self>) -> Result<(), String> {
        if let Some(m) = self.update_blocker() {
            return Err(m.into());
        }
        self.hearth_stop_all().await;
        // Un jeu ou un transfert a pu démarrer pendant l'arrêt (qui peut durer).
        match self.update_blocker() {
            Some(m) => Err(m.into()),
            None => Ok(()),
        }
    }
}
