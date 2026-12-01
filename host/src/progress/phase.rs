//! Phases de démarrage et profil appris.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Etapes d'un demarrage, dans l'ordre. Une etape ne peut qu'avancer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Phase {
    Java,
    Scan,
    Mixin,
    Bootstrap,
    ModLoad,
    Window,
    Resources,
    Textures,
    /// Ouverture d'un monde (lancement direct dans un monde) : visible seulement s'il se produit.
    World,
    Ready,
}

impl Phase {
    pub const ALL: [Phase; 10] = [
        Phase::Java,
        Phase::Scan,
        Phase::Mixin,
        Phase::Bootstrap,
        Phase::ModLoad,
        Phase::Window,
        Phase::Resources,
        Phase::Textures,
        Phase::World,
        Phase::Ready,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Phase::Java => "Démarrage de Java",
            Phase::Scan => "Recherche des mods",
            Phase::Mixin => "Préparation du code des mods",
            Phase::Bootstrap => "Initialisation du jeu",
            Phase::ModLoad => "Chargement des mods",
            Phase::Window => "Ouverture de la fenêtre",
            Phase::Resources => "Chargement des ressources",
            Phase::Textures => "Textures et son",
            Phase::World => "Chargement du monde",
            Phase::Ready => "Prêt",
        }
    }

    /// Phrase de la ligne principale quand l'etape est en cours.
    pub fn doing(self) -> &'static str {
        match self {
            Phase::Java => "Java démarre…",
            Phase::Scan => "Cubelink repère les mods installés…",
            Phase::Mixin => "Les mods adaptent le code du jeu…",
            Phase::Bootstrap => "Le jeu s'initialise…",
            Phase::ModLoad => "Les mods se chargent…",
            Phase::Window => "La fenêtre du jeu s'ouvre…",
            Phase::Resources => "Textures, modèles et sons sont lus…",
            Phase::Textures => "Les textures sont assemblées…",
            Phase::World => "Le monde se prépare…",
            Phase::Ready => "C'est prêt !",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Phase::Java => "java",
            Phase::Scan => "scan",
            Phase::Mixin => "mixin",
            Phase::Bootstrap => "bootstrap",
            Phase::ModLoad => "modload",
            Phase::Window => "window",
            Phase::Resources => "resources",
            Phase::Textures => "textures",
            Phase::World => "world",
            Phase::Ready => "ready",
        }
    }

    /// Etapes qui n'existent que pour un jeu avec mods.
    pub fn modded_only(self) -> bool {
        matches!(self, Phase::Scan | Phase::Mixin | Phase::ModLoad)
    }
}

/// Historique d'un modpack : temps de debut de chaque etape (ms depuis le lancement), compteurs, total.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Profile {
    pub total_ms: u64,
    pub starts_ms: BTreeMap<String, u64>,
    pub counts: BTreeMap<String, u32>,
    pub runs: u32,
}

impl Profile {
    pub fn load(path: &Path) -> Option<Profile> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    pub fn save(&self, path: &Path) {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default());
    }
}
