//! Effets d'une transition : application sous verrou, exécution verrou relâché.

use super::embedded;
use super::state::{Shared, State};
use crate::flow::{Effect, Event};
use std::time::Instant;

/// Effets d'une transition, avec ce qu'il faut pour les executer une fois le verrou relache.
pub struct Todo {
    pub(super) effects: Vec<Effect>,
    /// LA fenetre du jeu au moment de la transition.
    pub(super) current: Option<u32>,
}

impl Todo {
    pub(super) fn has(&self, e: impl Fn(&Effect) -> bool) -> bool {
        self.effects.iter().any(e)
    }

    /// Le rideau a ete (re)ferme par cette transition.
    pub(super) fn shows_curtain(&self) -> bool {
        self.has(|e| matches!(e, Effect::ShowCurtain { .. }))
    }
}

/// Passe `ev` a la machine et applique, sous le verrou, la part des effets qui ne touche que l'etat.
pub(super) fn dispatch(st: &mut State, ev: Event) -> Todo {
    let now = Instant::now();
    let effects = st.machine.apply(ev, now);
    let current = st.current;
    for e in &effects {
        match *e {
            Effect::ShowCurtain { fresh: true } => st.curtain_t0 = Some(now),
            Effect::Detach => {
                st.tracker = None;
                st.pids.clear();
                st.adopted.clear();
                st.origin.clear();
                st.current = None;
                st.shown_at = None;
                st.started = None;
                st.refused.clear();
                st.adopted_at.clear();
                st.pose_pending = false;
                st.reframed_at = None;
                st.close_asked = false;
                // `fullscreen` et `launcher_fs` restent : `embedded::end_fullscreen` (effet `Detach`) les solde et rend le launcher
                st.game_rect = None;
                st.stage_mapped = false;
                st.stage_rect = None;
            }
            Effect::CloseBarDone => {
                if let Some(c) = st.closer.as_mut() {
                    c.mark_exited();
                }
            }
            _ => {}
        }
    }
    if !st.machine.closing() {
        st.closer = None; // fermeture terminee, annulee ou oubliee (rideau rouvert)
    }
    Todo { effects, current }
}

/// Execute, verrou relache, les effets qui touchent les fenetres. Le minuteur est regle par le battement lui-meme.
pub(super) fn run(s: &Shared, todo: &Todo) {
    run_if(s, todo, |_| true);
}

/// Comme `run`, pour les seuls effets retenus par `keep`.
pub(super) fn run_if(s: &Shared, todo: &Todo, keep: impl Fn(&Effect) -> bool) {
    for e in todo.effects.iter().filter(|e| keep(e)) {
        match *e {
            Effect::ShowCurtain { .. } => embedded::curtain_on(s),
            Effect::HideCurtain => embedded::curtain_off(s),
            Effect::PlaceGame => {
                if let Some(g) = todo.current {
                    embedded::show_game(s, g);
                }
            }
            Effect::HideGame => {
                if let Some(g) = todo.current {
                    s.log("fenetre du jeu retiree de la zone de jeu (retour au launcher)");
                    embedded::hide_game(s, g);
                }
            }
            Effect::ClearRegion | Effect::SyncGame => embedded::sync(s),
            Effect::FocusGame => {
                if let Some(g) = todo.current {
                    embedded::foreground(s, g);
                }
            }
            Effect::Detach => {
                embedded::end_fullscreen(s, None);
                embedded::unstage(s)
            } // la scene vide ne reste pas affichee apres la fin du jeu
            Effect::CloseBarDone | Effect::Timer(_) => {}
        }
    }
    s.flush();
}
