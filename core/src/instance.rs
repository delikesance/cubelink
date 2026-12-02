//! Tâche I1 : création et lecture d'instances sur disque.
//!
//! Layout : `<instances_dir>/<id>/instance.json` (métadonnées) et `<id>/minecraft/` (dossier de jeu).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::types::{Error, Instance, InstanceArt, LoaderSpec, PackOrigin, Result};

mod args;
mod ram;
mod store;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_args;
#[cfg(test)]
mod tests_jvm;
mod validate;

pub use args::{default_jvm_args, idle_heap_release_args, split_args_shell, split_jvm_args};
pub use ram::{auto_ram_mb, effective_ram_mb, hearth_server_ram_mb};

const META_FILE: &str = "instance.json";
const META_TMP: &str = "instance.json.tmp";
const GAME_DIR: &str = "minecraft";
const ART_DIR: &str = "art";
const MAX_NAME_CHARS: usize = 64;
const MAX_ID_LEN: usize = 96;
pub const MIN_RAM_MB: u32 = 512;
pub const MAX_RAM_MB: u32 = 65536;
/// RAM d'une instance « Par défaut » : la valeur globale des paramètres, lue au lancement.
pub const RAM_DEFAULT: u32 = 0;

/// Valeur globale « Automatique » : la mémoire se calcule au lancement (`auto_ram_mb`) selon le PC et le nombre de mods.
pub const RAM_AUTO: u32 = 0;
/// Avant de rejoindre un ami : désactive l'écran d'accueil « accessibilité » de Minecraft (1.19.4+).
/// Sur un dossier de jeu neuf (sans `options.txt`), il s'affiche au premier lancement et bloque le
/// `--quickPlayMultiplayer` : le jeu ne se connecte jamais. Ne touche à rien d'autre dans `options.txt`.
pub fn skip_accessibility_onboarding(game_dir: &Path) -> std::io::Result<()> {
    let path = game_dir.join("options.txt");
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("onboardAccessibility:") {
                found = true;
                "onboardAccessibility:false".to_string()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        out.push("onboardAccessibility:false".into());
    }
    let new = out.join("\n") + "\n";
    if new != text {
        fs::create_dir_all(game_dir)?;
        fs::write(&path, new)?;
    }
    Ok(())
}

/// Origine d'une instance : créée par l'utilisateur ou reçue d'un ami.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InstanceKind {
    #[default]
    Own,
    Guest,
}

/// Forme sérialisée dans `instance.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredInstance {
    #[serde(flatten)]
    instance: Instance,
    /// Secondes depuis l'epoch Unix.
    created_at: i64,
    #[serde(default)]
    kind: InstanceKind,
    /// Créée à la main dans Cubelink (pas importée d'un modpack) : jamais d'illustration automatique.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    custom: bool,
}

/// Dossier ignoré par `list_with_issues`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedInstance {
    pub dir_name: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct InstanceStore {
    root: PathBuf,
}
