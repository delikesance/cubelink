//! Types publics : lanceurs reconnus et instances détectées.

use super::*;
use crate::types::LoaderSpec;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Lanceur d'origine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Launcher {
    Prism,
    Curseforge,
    Modrinth,
}

/// Une instance trouvée chez un autre lanceur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DetectedInstance {
    pub launcher: Launcher,
    pub name: String,
    /// Dossier de l'instance chez le lanceur d'origine (c'est ce chemin que l'import relit).
    pub path: String,
    pub minecraft: String,
    /// Loader et sa version ; la version est vide quand le lanceur ne la donne pas (Cubelink choisit la recommandée).
    pub loader: LoaderSpec,
    /// Nombre de mods (`.jar`, activés ou non).
    pub mod_count: u32,
    /// L'instance contient au moins un monde.
    pub has_saves: bool,
    /// Raison pour laquelle l'instance ne peut pas être importée (loader que Cubelink ne gère pas).
    pub unsupported: Option<String>,
}

impl DetectedInstance {
    /// Dossier de jeu (celui qui contient `mods/`, `saves/`…), déduit du lanceur et du dossier de l'instance.
    pub fn game_dir(&self) -> PathBuf {
        let p = Path::new(&self.path);
        match self.launcher {
            Launcher::Prism => prism_game_dir(p),
            Launcher::Curseforge | Launcher::Modrinth => p.to_path_buf(),
        }
    }
}

// ---------- Lecture bornée ----------
