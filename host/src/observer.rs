//! L'observateur de l'appelant : celui qui reçoit ce que l'hôte annonce (`HostEvent`), commun à Windows et X11.

use crate::health::{HostEvent, Observer};
use std::sync::Mutex;

/// Observateur de l'appelant, sous son propre verrou (distinct de l'état de l'hôte : il n'est tenu que le temps de cloner le
/// pointeur).
#[derive(Default)]
pub struct ObserverSlot(Mutex<Option<Observer>>);

impl ObserverSlot {
    /// Remplace l'observateur.
    pub fn set(&self, observer: Observer) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(observer);
    }

    /// Annonce `ev` à l'observateur. JAMAIS sous le verrou d'état : l'observateur est du code de l'appelant.
    pub fn emit(&self, ev: &HostEvent) {
        let observer = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(o) = observer {
            o(ev);
        }
    }
}
