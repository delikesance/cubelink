//! Deroulement de la vue (launcher <-> rideau <-> jeu) : machine a etats EXPLICITE et PURE.
//!
//! Aucun appel systeme ici : la couche Win32 (`win`) traduit ce qui se passe en [`Event`], les passe a [`Machine::apply`] avec
//! l'heure courante, puis execute les [`Effect`] rendus. Le temps est toujours un parametre (jamais `Instant::now()` ici) : tout
//! est testable sans fenetre, a la milliseconde pres.
//!
//! Le rideau a trois positions : retire ([`Flow::Launcher`], [`Flow::Pending`], [`Flow::InGame`], [`Flow::Panel`]), ferme ou en
//! train de se fermer ([`Flow::Closing`], [`Flow::Loading`], [`Flow::Held`], [`Flow::Switching`]) et en train de s'ouvrir
//! ([`Flow::Revealing`]). La fenetre du jeu n'est posee sur la zone de jeu, ou retiree, qu'a l'abri des panneaux fermes.

mod apply;
mod machine;
mod state;
mod timing;
mod types;

pub use machine::Machine;
pub use timing::{
    ease, Pace, CAPTION_SWITCH, CAPTION_TO_GAME, CAPTION_TO_LAUNCHER, CARD_IN_MS, CLOSE_MS, OPEN_DELAY_MS, OPEN_MS,
    QUICK_CARD_DELAY_MS,
};
pub use types::{bar_fraction, Bar, Cadence, Content, Effect, Event, Flow, Open, Shut, View};

#[cfg(test)]
mod tests;
