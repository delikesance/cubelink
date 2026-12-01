//! Vue instantanée remise au rideau.

use super::phase::Phase;
use std::time::Duration;

/// Ce que le rideau affiche, a un instant donne.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub phase: Phase,
    /// Ligne principale (« Les mods se chargent… »).
    pub doing: String,
    /// Fermeture propre d'un jeu (et non lancement).
    pub closing: bool,
    /// Etapes affichees (selon jeu vanilla / avec mods), avec etat.
    pub stages: Vec<StageView>,
    /// Avancement global 0..1 (monotone).
    pub fraction: f32,
    pub elapsed: Duration,
    /// Temps restant estime d'apres les lancements precedents ; `None` au premier lancement.
    pub remaining: Option<Duration>,
    /// Plus long que d'habitude pour l'etape en cours.
    pub overdue: bool,
    pub first_run: bool,
    /// Derniere activite du jeu (nom de mod, fichier...), si recente.
    pub activity: Option<String>,
    /// Temps depuis la derniere ligne du jeu.
    pub silent_for: Duration,
    pub detail: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StageView {
    pub phase: Phase,
    pub label: String,
    pub done: bool,
    pub current: bool,
    /// Duree reelle de l'etape terminee.
    pub took: Option<Duration>,
    /// Compteur de l'etape ("48 / 147").
    pub counter: Option<String>,
}
