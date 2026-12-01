//! Effets d'une transition : application sous verrou, exécution verrou relâché.

use super::state::{Shared, State};
use super::util::hw;
use super::WM_APP_CURTAIN_ON;
use super::{embedded, game_window, watch};
use crate::flow::{Effect, Event};
use std::time::Instant;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Effets d'une transition, avec ce qu'il faut pour les executer une fois le verrou relache.
pub struct Todo {
    pub(super) effects: Vec<Effect>,
    /// LA fenetre du jeu au moment de la transition.
    pub(super) current: Option<isize>,
    /// Fenetres adoptees (seulement si une decoupe est a retirer).
    pub(super) adopted: Vec<isize>,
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
    let mut adopted = Vec::new();
    for e in &effects {
        match *e {
            Effect::ShowCurtain { fresh: true } => st.curtain_t0 = Some(now),
            // `st.region` reste la decoupe REELLEMENT posee : c'est le fil du jeu qui la referme (en glissant) et la met a jour
            Effect::ClearRegion => adopted = st.adopted.clone(),
            Effect::Detach => {
                st.tracker = None;
                st.pids.clear();
                st.adopted.clear();
                st.adopting.clear();
                st.origin.clear();
                st.current = None;
                st.shown_at = None;
                st.started = None;
                st.refused.clear();
                st.shrugged.clear();
                st.exposed.clear();
                st.shown_early.clear();
                st.adopted_at.clear();
                st.pose_pending = false;
                st.reframed_at = None;
                st.close_asked = false;
                st.fullscreen_at = None;
                st.refocus = false;
                st.fullscreen = false; // le launcher le quitte de lui-meme quand le jeu n'est plus rattache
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
    Todo { effects, current, adopted }
}

/// Execute, verrou relache, les effets qui touchent les fenetres. Le minuteur est regle par le battement lui-meme.
pub(super) fn run(s: &Shared, todo: &Todo) {
    run_if(s, todo, |_| true);
}

/// Comme `run`, pour les seuls effets retenus par `keep`.
pub(super) fn run_if(s: &Shared, todo: &Todo, keep: impl Fn(&Effect) -> bool) {
    for e in todo.effects.iter().filter(|e| keep(e)) {
        unsafe {
            match *e {
                Effect::ShowCurtain { .. } => {
                    SendMessageW(s.host(), WM_APP_CURTAIN_ON, 0, 0);
                }
                Effect::HideCurtain => {
                    ShowWindow(s.curtain(), SW_HIDE);
                }
                Effect::PlaceGame => {
                    if let Some(g) = todo.current {
                        embedded::show_game(s, hw(g));
                    }
                }
                Effect::HideGame => {
                    if let Some(g) = todo.current {
                        s.log("fenetre du jeu retiree de la zone de jeu (retour au launcher)");
                        embedded::hide_game(s, hw(g));
                    }
                }
                Effect::ClearRegion => game_window::clear_region(s, todo.adopted.clone()),
                Effect::FocusGame => {
                    if let Some(g) = todo.current {
                        game_window::foreground(s, g);
                    }
                }
                Effect::SyncGame => embedded::sync(s),
                Effect::Detach => {
                    watch::set_hooks(0);
                }
                Effect::CloseBarDone | Effect::Timer(_) => {}
            }
        }
    }
}
