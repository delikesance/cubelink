//! Lecture de l'état du flux.

use super::timing::{ease, ms, part, Pace, CARD_IN_MS, COVERED, OPEN_DELAY_MS, QUICK_CARD_DELAY_MS};
use super::types::{Content, Flow, Open, Shut, View};
use std::time::Instant;

impl Flow {
    /// Vue visee : ce que le joueur verra une fois le rideau retire.
    pub fn view(&self) -> View {
        match *self {
            Flow::Launcher => View::Launcher,
            Flow::Pending | Flow::InGame | Flow::Panel { .. } | Flow::Closing { .. } | Flow::Loading { .. } => {
                View::Game
            }
            Flow::Held { to, .. } | Flow::Switching { to, .. } | Flow::Revealing { to, .. } => to,
        }
    }

    /// La fenetre du jeu est posee sur la zone de jeu.
    pub fn placed(&self) -> bool {
        match *self {
            Flow::Launcher | Flow::Pending => false,
            Flow::InGame | Flow::Panel { .. } => true,
            Flow::Closing { placed, .. }
            | Flow::Loading { placed, .. }
            | Flow::Held { placed, .. }
            | Flow::Switching { placed, .. }
            | Flow::Revealing { placed, .. } => placed,
        }
    }

    /// Le rideau est a l'ecran (ferme, en fermeture ou en ouverture).
    pub fn curtain_on(&self) -> bool {
        !matches!(self, Flow::Launcher | Flow::Pending | Flow::InGame | Flow::Panel { .. })
    }

    /// Le joueur est dans le jeu : fenetre du jeu posee, rideau retire.
    pub fn in_game(&self) -> bool {
        matches!(self, Flow::InGame | Flow::Panel { .. })
    }

    /// Largeur du panneau « en jeu » (0 = ferme).
    pub fn panel_width(&self) -> i32 {
        match *self {
            Flow::Panel { width } => width,
            _ => 0,
        }
    }

    /// Ce que le rideau affiche.
    pub fn content(&self) -> Content {
        match *self {
            Flow::Closing { .. } => Content::Close,
            Flow::Loading { bar, .. } => Content::Launch(bar),
            Flow::Revealing { content, .. } => content,
            _ => Content::Wait,
        }
    }

    /// Fermeture en cours ou terminee : (animation, contenu differe de `QUICK_CARD_DELAY_MS`).
    pub(super) fn shut(&self) -> Option<(Shut, bool)> {
        match *self {
            Flow::Closing { shut, .. } | Flow::Loading { shut, .. } | Flow::Held { shut, .. } => Some((shut, false)),
            Flow::Switching { shut, .. } => Some((shut, true)),
            _ => None,
        }
    }

    /// Etat des panneaux a `now` : (fermeture 0..1, opacite du contenu 0..1).
    pub fn levels(&self, now: Instant, pace: Pace) -> (f32, f32) {
        if let Flow::Revealing { open, .. } = *self {
            // ouverture : le contenu s'efface, puis les panneaux s'ecartent
            let e = ms(now, open.from);
            let card = (1.0 - e / (OPEN_DELAY_MS * 0.9)).clamp(0.0, 1.0) * open.card0;
            return (open.cover0 * (1.0 - ease(part(e - OPEN_DELAY_MS, pace.open_ms()))), card);
        }
        match self.shut() {
            Some((shut, quick)) => {
                let e = ms(now, shut.from);
                let cover = shut.cover0 + (1.0 - shut.cover0) * ease(part(e, pace.close_ms()));
                let delay = if quick { QUICK_CARD_DELAY_MS } else { 0.0 };
                let card = ((e - pace.close_ms() - delay) / CARD_IN_MS).clamp(0.0, 1.0);
                (cover, if cover >= COVERED { card } else { 0.0 })
            }
            None => (0.0, 0.0),
        }
    }

    /// Panneaux fermes : on peut basculer dessous sans que le joueur voie la coupure.
    pub fn covered(&self, now: Instant, pace: Pace) -> bool {
        self.shut().is_some() && self.levels(now, pace).0 >= COVERED
    }

    pub(super) fn set_placed(&mut self, v: bool) {
        match self {
            Flow::Closing { placed, .. }
            | Flow::Loading { placed, .. }
            | Flow::Held { placed, .. }
            | Flow::Switching { placed, .. }
            | Flow::Revealing { placed, .. } => *placed = v,
            Flow::InGame | Flow::Panel { .. } if !v => *self = Flow::Pending,
            _ => {}
        }
    }

    /// Debut d'ouverture a `now`, en continuite avec l'etat courant des panneaux et du contenu.
    pub(super) fn open(&self, now: Instant, pace: Pace) -> Open {
        let (cover, card) = self.levels(now, pace);
        Open { from: now, cover0: if cover >= COVERED { 1.0 } else { cover }, card0: card }
    }
}
