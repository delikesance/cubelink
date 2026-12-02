//! Fermeture du launcher contre démarrage du jeu.

use std::sync::atomic::AtomicBool;

/// Fermeture du launcher contre démarrage du jeu. Un java créé pendant que le launcher sort lui survivrait sans
/// personne pour le suivre (ni rideau, ni journal, ni arrêt propre) : dès que la fermeture est demandée plus aucun
/// jeu ne démarre, et un démarrage déjà engagé (du `spawn` jusqu'à ce que le jeu soit suivi) est attendu avant de
/// sortir. Chaque côté écrit son drapeau PUIS lit l'autre : au moins l'un des deux voit l'autre.
#[derive(Default)]
pub struct QuitGate {
    quitting: AtomicBool,
    spawning: AtomicBool,
}

/// Démarrage du jeu en cours ; le lâcher rend la main à une fermeture qui attend.
pub struct SpawnPass<'a>(&'a QuitGate);

impl Drop for SpawnPass<'_> {
    fn drop(&mut self) {
        self.0.spawning.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl QuitGate {
    /// La fermeture du launcher est demandée. Vrai : un démarrage de jeu est engagé, il faut attendre `spawning()`
    /// faux avant de sortir.
    pub fn begin_quit(&self) -> bool {
        self.quitting.store(true, std::sync::atomic::Ordering::SeqCst);
        self.spawning()
    }

    /// La fermeture n'a pas quitté l'application (Cubelink masqué en fond) : les lancements suivants sont de nouveau permis.
    pub fn cancel_quit(&self) {
        self.quitting.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn spawning(&self) -> bool {
        self.spawning.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Avant de créer le processus du jeu. `None` : le launcher se ferme, le jeu ne doit pas démarrer.
    pub fn enter_spawn(&self) -> Option<SpawnPass<'_>> {
        self.spawning.store(true, std::sync::atomic::Ordering::SeqCst);
        let pass = SpawnPass(self);
        if self.quitting() {
            return None;
        }
        Some(pass)
    }
}
