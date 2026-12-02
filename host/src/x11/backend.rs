//! La Scène X11 vue de la Scène commune (`crate::scene`).

use super::effects::{dispatch, run, Todo};
use super::state::{Shared, State};
use super::supervise::{fallback, on_reveal};
use super::{curtain_window, embedded, util, watch};
use crate::flow::Event;
use crate::health::FallbackReason;
use crate::observer::ObserverSlot;
use crate::scene::Backend;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard};
use x11rb::protocol::xproto::*;

/// La Scene X11 : l'API commune (`crate::scene`) sur ce systeme.
pub type GameHost = crate::scene::GameHost<Shared>;

/// Echelle de depart du rideau, avant le premier `set_scale` : `GDK_SCALE` s'il est valide, sinon 1.
pub(super) fn initial_scale(env: Option<&str>) -> f32 {
    env.and_then(|v| v.trim().parse::<f32>().ok()).map_or(1.0, sanitize_scale)
}

/// Echelle utilisable : finie et dans [1, 4] (une valeur aberrante donnerait un rideau vide ou enorme).
pub(super) fn sanitize_scale(v: f32) -> f32 {
    if v.is_finite() && v >= 1.0 {
        v.min(4.0)
    } else {
        1.0
    }
}

impl Backend for Shared {
    type Win = u32;
    type State = State;
    type Todo = Todo;

    fn observer(&self) -> &ObserverSlot {
        &self.observer
    }

    fn install(parent: isize) -> Result<Arc<Self>, String> {
        let parent = u32::try_from(parent).map_err(|_| "XID de fenetre invalide".to_string())?;
        Shared::install(parent)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        Shared::lock(self)
    }

    fn log(&self, m: String) {
        Shared::log(self, m);
    }

    fn dispatch(st: &mut State, ev: Event) -> Todo {
        dispatch(st, ev)
    }

    fn shows_curtain(todo: &Todo) -> bool {
        todo.shows_curtain()
    }

    fn has_effects(todo: &Todo) -> bool {
        !todo.effects.is_empty()
    }

    fn run(&self, todo: &Todo) {
        run(self, todo);
    }

    fn sync(&self) {
        embedded::sync(self);
        self.flush();
    }

    fn set_scale(&self, scale: f32) {
        let bits = sanitize_scale(scale).to_bits();
        if self.scale.swap(bits, Ordering::Relaxed) != bits && self.curtain_mapped.load(Ordering::SeqCst) {
            // `sync` ne redessine que si le rectangle bouge, et au repos (cadence arretee) aucun battement ne le ferait
            curtain_window::present(self);
            self.flush();
        }
    }

    fn reset_for_watch(st: &mut State) {
        st.origin.clear();
        st.refused.clear();
        st.game_rect = None;
        st.scanned_at = None;
    }

    fn start_watch(&self, pid: u32) {
        self.log(format!("hooks poses sur le processus {pid} (evenements X11 de la racine)"));
        watch::scan(self, true); // fenetres deja creees avant `watch`
        curtain_window::request_sync(self); // relance le minuteur (filet de securite, gardes) s'il etait arrete
    }

    fn reveal(&self, cancel: bool) {
        on_reveal(self, cancel);
    }

    fn ask_close(&self, w: u32) {
        util::ask_close(&self.conn, &self.atoms, w);
    }

    fn fallback(&self, reason: FallbackReason, detail: String) -> bool {
        fallback(self, reason, detail)
    }

    /// Arrete les fils et detruit la scene et le rideau (les fenetres du jeu ne sont pas touchees : un jeu encore dans la scene
    /// est d'abord rendu au bureau, jamais detruit avec elle).
    fn shutdown(&self) {
        // un jeu encore dans la scene serait detruit avec elle (BadWindow) : on le rend d'abord au bureau (sans effet sans jeu surveille)
        fallback(self, FallbackReason::Requested, "hote arrete".into());
        embedded::end_fullscreen(self, None); // jamais de launcher laisse en plein ecran (sans effet si deja solde)
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.conn.destroy_window(self.curtain);
        let _ = self.conn.destroy_window(self.stage);
        let ev = ClientMessageEvent::new(32, self.parent, self.atoms._CUBELINK_HOST, [0u32; 5]);
        let _ = self.conn.send_event(false, self.parent, EventMask::STRUCTURE_NOTIFY, ev); // reveille le fil des evenements
        self.flush();
        if let Some(t) = self.ticker.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            t.unpark();
        }
    }
}
