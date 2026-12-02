//! La Scène Windows vue de la Scène commune (`crate::scene`).

use super::effects::{dispatch, run, Todo};
use super::state::{Shared, State};
use super::supervise::fallback;
use super::util::hw;
use super::WM_APP_REVEAL;
use super::{curtain_window, embedded, watch};
use crate::flow::Event;
use crate::health::FallbackReason;
use crate::observer::ObserverSlot;
use crate::scene::Backend;
use std::sync::{Arc, MutexGuard};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// La Scene Windows : l'API commune (`crate::scene`) sur ce systeme.
pub type GameHost = crate::scene::GameHost<Shared>;

impl Backend for Shared {
    type Win = isize;
    type State = State;
    type Todo = Todo;

    fn observer(&self) -> &ObserverSlot {
        &self.observer
    }

    fn install(parent: isize) -> Result<Arc<Self>, String> {
        let s = Shared::install(parent)?;
        unsafe { embedded::create(&s)? };
        watch::start()?;
        Ok(s)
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
        unsafe { embedded::sync(self) };
    }

    fn reset_for_watch(st: &mut State) {
        st.adopting.clear();
        st.origin.clear();
        st.refused.clear();
        st.shrugged.clear();
        st.exposed.clear();
        st.shown_early.clear();
    }

    fn start_watch(&self, pid: u32) {
        if !watch::set_hooks(pid) {
            fallback(self, FallbackReason::HookFailed, "fil de surveillance des fenetres injoignable".into());
        }
        curtain_window::request_sync(self); // relance le minuteur (filet de securite, gardes) s'il etait arrete
    }

    fn reveal(&self, cancel: bool) {
        // l'ouverture se fait sur le fil de l'interface (qui possede le rideau)
        unsafe { SendMessageW(self.host(), WM_APP_REVEAL, usize::from(cancel), 0) };
    }

    fn ask_close(&self, w: isize) {
        unsafe { PostMessageW(hw(w), WM_CLOSE, 0, 0) };
    }

    fn fallback(&self, reason: FallbackReason, detail: String) -> bool {
        fallback(self, reason, detail)
    }
}
