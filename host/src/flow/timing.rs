//! Durées, allures et courbes d'animation du rideau.

use std::time::Instant;

/// Fermeture des deux panneaux.
pub const CLOSE_MS: f32 = 520.0;

/// Apparition du contenu (logo, titre, barre) une fois les panneaux fermes.
pub const CARD_IN_MS: f32 = 260.0;

/// Passage launcher <-> jeu : l'ecran de chargement n'apparait que si le basculement dure plus que ca (sinon : panneaux seuls).
pub const QUICK_CARD_DELAY_MS: f32 = 2000.0;

/// Delai avant l'ouverture (le contenu s'efface d'abord).
pub const OPEN_DELAY_MS: f32 = 170.0;

/// Ouverture des deux panneaux.
pub const OPEN_MS: f32 = 650.0;

/// Legendes du rideau (voir `curtain::Model::caption`).
pub const CAPTION_SWITCH: &str = "Changement de modpack";

pub const CAPTION_TO_LAUNCHER: &str = "Retour au launcher";

pub const CAPTION_TO_GAME: &str = "Retour au jeu";

/// Panneaux consideres comme fermes a partir de ce niveau.
pub(super) const COVERED: f32 = 0.999;

/// Allure des panneaux. `Calm` (mouvement reduit, preference systeme) : aucun glissement, les panneaux sont poses puis retires d'un
/// bloc. Les fondus du contenu (opacite, pas un mouvement) et le delai d'ouverture restent : c'est ce delai, panneaux fermes, qui
/// cache la pose ou le retrait de la fenetre du jeu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pace {
    #[default]
    Normal,
    Calm,
}

impl Pace {
    /// Duree de la fermeture des panneaux.
    pub fn close_ms(self) -> f32 {
        match self {
            Pace::Normal => CLOSE_MS,
            Pace::Calm => 0.0,
        }
    }

    /// Duree de l'ouverture des panneaux.
    pub fn open_ms(self) -> f32 {
        match self {
            Pace::Normal => OPEN_MS,
            Pace::Calm => 0.0,
        }
    }
}

/// Part ecoulee d'une duree `dur` apres `e` ms ; une duree nulle est terminee des son debut (jamais de division par zero).
pub(super) fn part(e: f32, dur: f32) -> f32 {
    if dur > 0.0 {
        e / dur
    } else if e >= 0.0 {
        1.0
    } else {
        0.0
    }
}

/// Acceleration puis ralentissement (cubique), 0..1 -> 0..1.
pub fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

pub(super) fn ms(now: Instant, from: Instant) -> f32 {
    now.saturating_duration_since(from).as_secs_f32() * 1000.0
}
