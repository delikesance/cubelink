//! Transitions de la machine.

use super::machine::Machine;
use super::timing::{ms, OPEN_DELAY_MS};
use super::types::{Bar, Content, Effect, Event, Flow, Shut, View};
use std::time::Instant;

impl Machine {
    /// Transition sans mutation : (nouvel etat, effets).
    pub fn step(mut self, ev: Event, now: Instant) -> (Machine, Vec<Effect>) {
        let fx = self.apply(ev, now);
        (self, fx)
    }

    /// Applique `ev` a l'instant `now` et rend les effets a executer, dans l'ordre.
    pub fn apply(&mut self, ev: Event, now: Instant) -> Vec<Effect> {
        let mut fx = Vec::new();
        match ev {
            Event::BeginLaunch => {
                // la fermeture de l'ancien jeu vient d'occuper la premiere moitie de la barre
                let bar = if self.closing { Bar::SecondHalf } else { Bar::Full };
                self.closing = false;
                let (shut, placed) = self.cover(now, &mut fx);
                self.flow = Flow::Loading { shut, placed, bar };
            }
            Event::BeginClose => {
                self.closing = true;
                let (shut, placed) = self.cover(now, &mut fx);
                self.flow = Flow::Closing { shut, placed };
            }
            Event::Hold => {
                if self.flow.shut().is_some() {
                    fx.push(Effect::ShowCurtain { fresh: false }); // deja ferme : seul le texte change
                } else {
                    let to = self.flow.view();
                    let (shut, placed) = self.cover(now, &mut fx);
                    self.flow = Flow::Held { shut, to, placed };
                }
            }
            Event::Reveal => self.reveal(now, &mut fx),
            Event::CloseAbandoned => self.abandon_close(),
            Event::CancelClose => {
                self.abandon_close();
                self.reveal(now, &mut fx);
            }
            Event::GameExited => {
                self.close_panel(&mut fx);
                if self.closing {
                    fx.push(Effect::CloseBarDone);
                } else {
                    self.leave(now, &mut fx);
                }
            }
            Event::Leave => self.leave(now, &mut fx),
            Event::SetView(to) => {
                self.close_panel(&mut fx);
                // deja la bonne vue et aucun basculement en cours : rien a faire
                if self.flow.view() != to || matches!(self.flow, Flow::Switching { .. }) {
                    let (shut, placed) = self.cover(now, &mut fx);
                    self.flow = Flow::Switching { shut, to, placed };
                }
            }
            Event::Watch => {
                self.close_panel(&mut fx);
                self.attached = true;
                self.window = false;
                self.flow.set_placed(false);
            }
            Event::WindowShown => self.window = true,
            Event::PanelOpen { width } => {
                if self.flow == Flow::InGame && self.window {
                    self.flow = Flow::Panel { width };
                    fx.push(Effect::SyncGame);
                }
            }
            Event::PanelClose => {
                if self.close_panel(&mut fx) {
                    fx.push(Effect::FocusGame);
                }
            }
            Event::Tick => self.tick(now, &mut fx),
        }
        fx
    }

    /// Ferme le panneau « en jeu » s'il est ouvert. Vrai s'il l'etait.
    fn close_panel(&mut self, fx: &mut Vec<Effect>) -> bool {
        let was = matches!(self.flow, Flow::Panel { .. });
        if was {
            self.flow = Flow::InGame;
            fx.push(Effect::ClearRegion);
        }
        was
    }

    /// Ferme le rideau (ou le laisse ferme) : animation a reprendre et position de la fenetre du jeu. Depuis une ouverture en cours,
    /// les panneaux repartent de leur position actuelle.
    pub(super) fn cover(&mut self, now: Instant, fx: &mut Vec<Effect>) -> (Shut, bool) {
        self.close_panel(fx);
        let placed = self.flow.placed();
        let (shut, fresh) = match self.flow.shut() {
            Some((shut, _)) => (shut, false),
            None if self.flow.curtain_on() => (Shut { from: now, cover0: self.flow.levels(now, self.pace).0 }, false),
            None => (Shut { from: now, cover0: 0.0 }, true),
        };
        fx.push(Effect::ShowCurtain { fresh });
        (shut, placed)
    }

    fn reveal(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        let open = self.flow.open(now, self.pace);
        match self.flow {
            Flow::Loading { placed, bar, .. } => {
                self.flow = Flow::Revealing { open, to: View::Game, placed, content: Content::Launch(bar) }
            }
            Flow::Closing { placed, .. } => {
                self.flow = Flow::Revealing { open, to: View::Game, placed, content: Content::Close }
            }
            Flow::Held { to, placed, .. } => self.flow = Flow::Revealing { open, to, placed, content: Content::Wait },
            // rideau deja retire sur la vue « jeu » alors que la fenetre attendait hors ecran : elle arrive telle quelle
            Flow::Pending if self.window => {
                self.flow = Flow::InGame;
                fx.push(Effect::PlaceGame);
            }
            // un basculement se rouvre tout seul ; ailleurs il n'y a rien a ouvrir
            _ => {}
        }
    }

    fn abandon_close(&mut self) {
        self.closing = false;
        match self.flow {
            Flow::Closing { shut, placed } => self.flow = Flow::Held { shut, to: View::Game, placed },
            Flow::Revealing { open, to, placed, content: Content::Close } => {
                self.flow = Flow::Revealing { open, to, placed, content: Content::Wait }
            }
            _ => {}
        }
    }

    /// Le jeu est parti : retour au launcher sous les panneaux.
    fn leave(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        self.close_panel(fx);
        self.closing = false;
        self.attached = false;
        self.window = false;
        self.flow.set_placed(false); // la fenetre du jeu n'existe plus : rien a cacher
        fx.push(Effect::Detach);
        let (shut, _) = self.cover(now, fx);
        self.flow = Flow::Switching { shut, to: View::Launcher, placed: false };
    }

    fn tick(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        // 1. pose / retrait de la fenetre du jeu : seulement sous les panneaux fermes (ou pendant qu'ils s'ouvrent sur le jeu)
        let covered = self.flow.covered(now, self.pace);
        if self.window {
            let (to, placed) = (self.flow.view(), self.flow.placed());
            if to == View::Game && !placed && (covered || matches!(self.flow, Flow::Revealing { .. })) {
                self.flow.set_placed(true);
                fx.push(Effect::PlaceGame);
            } else if to == View::Launcher && placed && covered {
                self.flow.set_placed(false);
                fx.push(Effect::HideGame);
            }
        }
        // 2. basculement fait sous les panneaux (ou plus de fenetre de jeu a attendre) : ils se rouvrent
        if let Flow::Switching { to, placed, .. } = self.flow {
            if covered && (placed == (to == View::Game) || !self.window) {
                self.flow =
                    Flow::Revealing { open: self.flow.open(now, self.pace), to, placed, content: Content::Wait };
            }
        }
        // 3. panneaux ouverts : le rideau se retire
        if let Flow::Revealing { open, to, placed, .. } = self.flow {
            if ms(now, open.from) >= OPEN_DELAY_MS + self.pace.open_ms() {
                self.flow = match (to, placed) {
                    (View::Game, true) => Flow::InGame,
                    (View::Game, false) => Flow::Pending,
                    (View::Launcher, false) => Flow::Launcher,
                    (View::Launcher, true) => {
                        fx.push(Effect::HideGame); // ouverture forcee avant le retrait : jamais de jeu visible sur la vue launcher
                        Flow::Launcher
                    }
                };
                self.closing = false;
                fx.push(Effect::HideCurtain);
            }
        }
        fx.push(Effect::Timer(self.cadence()));
    }
}
