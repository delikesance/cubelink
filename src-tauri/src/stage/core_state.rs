//! Cœur partagé de la Scène : état, journal, événements, début et fin de lancement, replis.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use super::health::{Ending, FallbackNotice, Health, StageState, REASON_REQUESTED};
use crate::stage_log::Outbox;
use crate::state::{lock, EventSink};

/// Tout ce qui ne depend pas de la fenetre native : partage avec l'observateur de l'hote (appele depuis SES fils), donc sans
/// jamais toucher a l'hote ici.
#[derive(Default)]
pub(super) struct Core {
    pub(super) sink: OnceLock<EventSink>,
    pub(super) last: Mutex<StageState>,
    pub(super) health: Mutex<Health>,
    /// Le lancement en cours est dans la Scene (de `begin` au repli ou a la fin du jeu).
    pub(super) live: AtomicBool,
    /// Rideau ferme pour un changement de modpack (`begin_close`) : il attend le `begin` du jeu suivant, ou `abort_switch`.
    pub(super) switching: AtomicBool,
    /// Le rideau a ete ouvert sur le jeu de ce lancement : le joueur a pu y ouvrir un monde, il ne se ferme plus que proprement.
    /// Avant cela (preparation, chargement) le jeu n'a rien a enregistrer et peut etre arrete net.
    pub(super) revealed: AtomicBool,
    /// Le launcher se ferme : le rideau ne s'ouvre plus sur aucun jeu (sinon la croix aurait « lance » le jeu).
    pub(super) no_reveal: AtomicBool,
    /// Code de sortie du jeu, s'il s'est termine de lui-meme (pour la ligne de fin du journal).
    pub(super) exit_code: Mutex<Option<i32>>,
    /// Reglage « Jeu integre ».
    pub(super) wanted: AtomicBool,
    /// Mouvement reduit transmis a l'hote (pour ne journaliser que les changements).
    pub(super) calm: AtomicBool,
    /// Journal et envois differes ; absent en test et hors Windows (tout se fait alors sur place, sans journal).
    pub(super) outbox: OnceLock<Outbox>,
}

impl Core {
    pub(super) fn note(&self, source: &str, msg: &str) {
        if let Some(o) = self.outbox.get() {
            o.line(source, msg);
        }
    }

    pub(super) fn staged(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    /// Publie l'etat s'il a change. `deferred` : l'envoi a l'interface part du fil de sortie (appel depuis un fil de l'hote, qui
    /// ne doit pas attendre la fenetre du launcher).
    pub(super) fn set_state(&self, mut now: StageState, deferred: bool) {
        let mut last = lock(&self.last);
        // Un repli a pu arriver entre le calcul de `now` et ici : il a le dernier mot.
        if now.attached && !self.staged() {
            now = StageState::default();
        }
        if *last == now {
            return;
        }
        *last = now;
        // Envoye sous le verrou : deux publications concurrentes arrivent a l'interface dans l'ordre ou elles ont ete decidees.
        if let Ok(v) = serde_json::to_value(now) {
            self.emit("stage://state", v, deferred);
        }
    }

    pub(super) fn emit(&self, name: &'static str, payload: serde_json::Value, deferred: bool) {
        let Some(sink) = self.sink.get() else { return };
        match self.outbox.get() {
            Some(o) if deferred => {
                let sink = sink.clone();
                o.run(Box::new(move || sink(name, payload)));
            }
            _ => sink(name, payload),
        }
    }

    pub(super) fn begin_launch(&self) {
        lock(&self.health).begin();
        *lock(&self.exit_code) = None;
        self.switching.store(false, Ordering::SeqCst);
        self.revealed.store(false, Ordering::SeqCst);
        self.live.store(true, Ordering::SeqCst);
    }

    /// Fin de la tache de jeu (sans effet la deuxieme fois : `run_finished` peut etre appele par plusieurs filets).
    pub(super) fn end_launch(&self) -> Ending {
        let fell_back = lock(&self.health).finish();
        if self.live.swap(false, Ordering::SeqCst) {
            Ending::Staged
        } else if fell_back {
            Ending::FellBack
        } else {
            Ending::Outside
        }
    }

    // --- observateur de l'hote : appele depuis ses fils, doit rendre la main vite et ne jamais rappeler l'hote ---

    #[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
    pub(super) fn on_log(&self, line: &str) {
        self.note("hote", line);
    }

    #[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
    pub(super) fn on_adopted(&self, class: &str, after_ms: u64) {
        lock(&self.health).adopted();
        self.note("hote", &format!("fenetre du jeu adoptee (classe {class}, apres {after_ms} ms)"));
    }

    /// Le jeu entre ou sort du plein ecran : l'interface met la fenetre du launcher en plein ecran pour lui (`stage://fullscreen`).
    #[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
    pub(super) fn on_fullscreen(&self, on: bool) {
        self.emit("stage://fullscreen", serde_json::Value::Bool(on), true);
    }

    /// L'hote a rendu sa fenetre au jeu : a partir d'ici le lancement en cours se comporte comme hors Scene (plus de rideau a
    /// ouvrir, plus de sortie a suivre, fermer le launcher ne ferme plus le jeu).
    #[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
    pub(super) fn on_fallback(&self, reason: &str, detail: &str) {
        self.live.store(false, Ordering::SeqCst);
        let cut = lock(&self.health).fallback(reason != REASON_REQUESTED, reason);
        self.note("hote", &format!("repli ({reason}) : {detail}"));
        if let Some(reasons) = &cut {
            self.note("launcher", &session_off_line(reasons));
        }
        let session_off = cut.is_some();
        self.set_state(StageState::default(), true);
        if let Ok(v) = serde_json::to_value(FallbackNotice { reason: reason.to_string(), session_off }) {
            self.emit("stage://fallback", v, true);
        }
    }
}

/// Pur : ligne du journal a la coupure de session, avec la raison de chacun des replis qui l'ont decidee.
pub fn session_off_line(reasons: &[String]) -> String {
    format!(
        "Scene desactivee pour la session (jusqu'au reessai du joueur ou au redemarrage de Cubelink) : {} replis de suite ({}) ; le reglage enregistre ne change pas",
        reasons.len(),
        reasons.join(", puis ")
    )
}

/// Pur : ligne du journal a la fin d'un jeu sorti de la Scene par un repli (l'hote, deja revenu au launcher, n'en dit rien).
pub fn fell_back_exit_line(code: Option<i32>) -> String {
    match code {
        Some(c) => format!("jeu termine (hors Scene apres repli), code de sortie {c}"),
        None => "jeu termine (hors Scene apres repli)".to_string(),
    }
}
