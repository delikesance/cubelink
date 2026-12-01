//! La machine à états : construction et lecture.

use super::timing::Pace;
use super::types::{Cadence, Content, Flow, View};
use std::time::Instant;

/// La machine : l'etat de la vue et les trois faits qui le traversent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    pub(super) flow: Flow,
    /// La fenetre du jeu surveille est connue (apparue).
    pub(super) window: bool,
    /// Un processus de jeu est rattache (surveille).
    pub(super) attached: bool,
    /// Fermeture propre de l'ancien jeu en cours : sa fin n'est pas un retour au launcher, et le lancement qui suit prend la
    /// seconde moitie de la barre.
    pub(super) closing: bool,
    /// Allure des panneaux (mouvement reduit).
    pub(super) pace: Pace,
}

impl Default for Machine {
    fn default() -> Self {
        Machine::new()
    }
}

impl Machine {
    pub fn new() -> Machine {
        Machine { flow: Flow::Launcher, window: false, attached: false, closing: false, pace: Pace::Normal }
    }

    /// Mouvement reduit : les panneaux ne glissent plus (voir [`Pace`]). Pris en compte tout de suite, animation en cours comprise.
    pub fn set_calm(&mut self, calm: bool) {
        self.pace = if calm { Pace::Calm } else { Pace::Normal };
    }

    pub fn calm(&self) -> bool {
        self.pace == Pace::Calm
    }

    pub fn flow(&self) -> Flow {
        self.flow
    }

    pub fn view(&self) -> View {
        self.flow.view()
    }

    pub fn in_game(&self) -> bool {
        self.flow.in_game()
    }

    pub fn panel_width(&self) -> i32 {
        self.flow.panel_width()
    }

    pub fn content(&self) -> Content {
        self.flow.content()
    }

    pub fn levels(&self, now: Instant) -> (f32, f32) {
        self.flow.levels(now, self.pace)
    }

    /// Une fermeture propre de l'ancien jeu est en cours.
    pub fn closing(&self) -> bool {
        self.closing
    }

    /// La fenetre du jeu est connue.
    pub fn window(&self) -> bool {
        self.window
    }

    /// Un processus de jeu est rattache.
    pub fn attached(&self) -> bool {
        self.attached
    }

    /// Cadence du minuteur dans l'etat courant.
    pub fn cadence(&self) -> Cadence {
        if self.flow.curtain_on() {
            Cadence::Fast
        } else if self.attached {
            Cadence::Slow
        } else {
            Cadence::Off
        }
    }
}
