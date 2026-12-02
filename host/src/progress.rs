//! Suivi REEL du demarrage d'un jeu, a partir de sa sortie (journal) : phase courante, compteurs, derniere activite, et
//! estimation du temps restant APPRISE des lancements precedents du meme modpack. Aucune dependance systeme : le meme code
//! servira sur toutes les plateformes (le launcher lui passe les lignes de `LaunchEvent::Output`).

mod closer;
mod estimate;
mod feed;
mod lines;
mod phase;
mod snapshot;
mod tracker;

pub use closer::{ClosePhase, Closer};
pub use lines::{count_jars, feed_tracker, is_noise, line_body};
pub use phase::{Phase, Profile};
pub use snapshot::{Snapshot, StageView};
pub use tracker::Tracker;

#[cfg(test)]
mod tests;
