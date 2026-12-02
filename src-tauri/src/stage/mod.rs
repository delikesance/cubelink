//! Zone de jeu integree au launcher (Windows) : la fenetre native du jeu est adoptee DANS la fenetre du launcher, sous la barre
//! de titre, et un rideau (deux panneaux, barre de chargement) masque les lancements et les changements de modpack. Voir le crate
//! `cubelink-host`. Hors Windows (ou en mode test) tout est inerte : le jeu garde sa propre fenetre.
//!
//! Filets de securite, tous ici :
//! - reglage « Jeu integre » (`set_wanted`) : lu au lancement, un jeu deja ouvert n'est jamais arrache a la fenetre ;
//! - repli : quand l'hote renonce (`HostEvent::Fallback`), le lancement en cours n'est plus « dans la Scene » (`staged`),
//!   l'interface redevient celle du launcher et le joueur est prevenu (`stage://fallback`) ;
//! - apres `MAX_FALLBACK_STREAK` replis de suite, la Scene est coupee pour la session (le reglage enregistre ne bouge pas), jusqu'a `Stage::retry`
//!   (bouton « Reessayer dans Cubelink ») ou au redemarrage du processus : fermer la fenetre ne fait que la masquer ;
//! - un rideau ferme a toujours une suite : tout lancement qui n'a pas lieu apres un changement de modpack rouvre le rideau
//!   sur le launcher (`abort_switch`), toute tache de jeu qui s'arrete le rouvre aussi (`run_finished`) ;
//! - tout est consigne dans `logs/stage.log` (voir `stage_log`).
//!
//! Fichiers : `mod.rs` (etat, sante et pilotage de l'hote), `platform.rs` (ce qui depend du systeme : identifiant natif de la
//! fenetre, X11 joignable), `commands.rs` (commandes Tauri `stage_*`), `fake.rs` (faux hote des tests), `tests.rs`.
//!
//! Deux questions distinctes, a ne pas confondre : `available()` (le PROCHAIN lancement ira-t-il dans la Scene ?) et
//! `staged()` (le lancement EN COURS y est-il ?).

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use crate::stage_log::Outbox;
use crate::state::lock;

pub mod commands;
mod core_state;
#[cfg(test)]
pub(crate) mod fake;
mod game;
mod health;
mod host_api;
mod layout;
mod platform;
#[cfg(test)]
mod tests;
mod window;

use core_state::Core;
pub use core_state::{fell_back_exit_line, session_off_line};
pub use health::{Ending, FallbackNotice, Health, StageState, MAX_FALLBACK_STREAK, READY_MAX, READY_QUIET};
pub(crate) use host_api::HostApi;
pub use host_api::{hide_first_window, hide_start_switch};
pub use layout::Layout;
#[allow(unused_imports)] // selon le systeme, une partie seulement sert ici (le reste aux commandes et aux tests)
use platform::*;

#[derive(Default)]
pub struct Stage {
    host: OnceLock<Box<dyn HostApi>>,
    core: Arc<Core>,
    /// Derniere geometrie publiee par l'interface.
    layout: Mutex<Option<Layout>>,
}

impl Stage {
    pub fn state(&self) -> StageState {
        *lock(&self.core.last)
    }

    /// Ouvre le journal permanent (`<dir>/stage.log`). Sans cet appel (tests, hors Windows) rien n'est ecrit.
    pub fn open_log(&self, dir: &Path) {
        match Outbox::start(dir.join(crate::stage_log::FILE_NAME)) {
            Ok(o) => {
                let _ = self.core.outbox.set(o);
            }
            Err(e) => tracing::warn!("journal de la zone de jeu indisponible : {e}"),
        }
    }

    /// Une decision du launcher, consignee dans le journal.
    pub fn note(&self, msg: &str) {
        self.core.note("launcher", msg);
    }

    /// Reglage « Jeu integre » : pris en compte au prochain lancement.
    pub fn set_wanted(&self, on: bool) {
        if self.core.wanted.swap(on, Ordering::SeqCst) != on {
            self.note(if on {
                "reglage « Jeu integre » active (prochain lancement)"
            } else {
                "reglage « Jeu integre » desactive (prochain lancement)"
            });
        }
    }

    pub fn wanted(&self) -> bool {
        self.core.wanted.load(Ordering::SeqCst)
    }

    /// Le joueur demande a la Scene de reessayer (`stage_retry`) : la sante repart de zero, le PROCHAIN lancement repasse par
    /// la Scene (le lancement en cours, s'il est deja dans sa propre fenetre, n'y revient pas). Rend `available()` : faux si
    /// l'hote est absent ou si le reglage « Jeu integre » est desactive, pour que l'interface puisse l'expliquer.
    pub fn retry(&self) -> bool {
        lock(&self.core.health).reset();
        self.note("Scene reactivee par le joueur (reessai apres des replis)");
        self.available()
    }

    /// Le lancement EN COURS est dans la Scene : rideau a piloter, sortie du jeu a suivre, panneau « en jeu » possible. Faux
    /// des qu'un repli a rendu sa fenetre au jeu, et entre deux lancements.
    pub fn staged(&self) -> bool {
        self.core.staged()
    }

    /// Pourquoi le prochain lancement n'ira pas dans la Scene (`None` : il ira).
    pub fn unavailable_reason(&self) -> Option<&'static str> {
        if !self.has_host() {
            Some("zone de jeu integree absente")
        } else if !self.wanted() {
            Some("reglage « Jeu integre » desactive")
        } else if lock(&self.core.health).off() {
            Some("Scene desactivee pour la session apres des replis")
        } else {
            None
        }
    }

    /// Le PROCHAIN lancement ira dans la Scene : hote present, reglage active, pas de coupure de session.
    pub fn available(&self) -> bool {
        self.unavailable_reason().is_none()
    }
}
