//! Arrêt du backend et coupure réseau d'essai.

use super::IrohBackend;
use crate::state::lock;

impl IrohBackend {
    /// Test : fait échouer le n-ième téléchargement de fichier (1 = premier) par une coupure.
    pub fn inject_cut_at_fetch(&self, n: usize) {
        *lock(&self.cut_at) = Some(n);
    }

    /// Test : vrai si la coupure injectée a eu lieu.
    pub fn cut_consumed(&self) -> bool {
        lock(&self.cut_at).is_none()
    }

    pub async fn shutdown(&self) {
        self.hearth.shutdown().await;
        self.close_guest_tunnel().await;
        self.presence.stop().await;
        let _ = self.router.shutdown().await;
        self.friends_db.close();
    }
}
