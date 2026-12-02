//! Recherche des instances connues ou d'un dossier choisi.

use super::*;
use crate::types::{Error, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Dossiers de base servant à chercher les lanceurs (injectables pour les tests).
#[derive(Debug, Clone, Default)]
pub struct Roots {
    /// `%APPDATA%` (Windows).
    pub appdata: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// `$XDG_DATA_HOME`, par défaut `~/.local/share` (Linux).
    pub data_home: Option<PathBuf>,
}

impl Roots {
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = var("USERPROFILE").or_else(|| var("HOME"));
        let data_home = var("XDG_DATA_HOME").or_else(|| home.as_ref().map(|h| h.join(".local/share")));
        Self { appdata: var("APPDATA"), home, data_home }
    }
}

pub(super) fn scan_prism_dir(instances: &Path) -> Vec<DetectedInstance> {
    subdirs(instances).iter().filter_map(|d| read_prism(d)).collect()
}

pub(super) fn scan_curseforge_dir(instances: &Path) -> Vec<DetectedInstance> {
    subdirs(instances).iter().filter_map(|d| read_curseforge(d)).collect()
}

pub(super) fn dedup(list: Vec<DetectedInstance>) -> Vec<DetectedInstance> {
    let mut seen = BTreeSet::new();
    list.into_iter()
        .filter(|d| {
            seen.insert((d.launcher as u8, fs::canonicalize(&d.path).unwrap_or_else(|_| PathBuf::from(&d.path))))
        })
        .collect()
}

/// Cherche les instances dans les dossiers habituels des trois lanceurs. Un dossier absent est ignoré sans erreur.
pub fn scan_known(roots: &Roots) -> Vec<DetectedInstance> {
    let mut prism: Vec<PathBuf> = Vec::new();
    let mut modrinth: Vec<PathBuf> = Vec::new();
    let mut cf: Vec<PathBuf> = Vec::new();
    if let Some(a) = &roots.appdata {
        prism.push(a.join("PrismLauncher"));
        modrinth.push(a.join("ModrinthApp"));
    }
    if let Some(d) = &roots.data_home {
        prism.push(d.join("PrismLauncher"));
        modrinth.push(d.join("ModrinthApp"));
    }
    if let Some(h) = &roots.home {
        prism.push(h.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"));
        modrinth.push(h.join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp"));
        cf.push(h.join("curseforge/minecraft/Instances"));
    }
    let mut out = Vec::new();
    for r in prism {
        out.extend(scan_prism_dir(&r.join("instances")));
    }
    for r in modrinth {
        out.extend(scan_modrinth(&r));
    }
    for r in cf {
        out.extend(scan_curseforge_dir(&r));
    }
    dedup(out)
}

/// Instances d'un dossier choisi à la main : une instance, un dossier d'instances (`instances/`, `Instances/`) ou la
/// racine d'un lanceur (Prism, Modrinth App, CurseForge).
pub fn scan_folder(path: &Path) -> Vec<DetectedInstance> {
    if !real_dir(path) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(i) = read_prism(path).or_else(|| read_curseforge(path)) {
        out.push(i);
    } else {
        out.extend(scan_prism_dir(path));
        out.extend(scan_curseforge_dir(path));
        for sub in ["instances", "Instances", "minecraft/Instances"] {
            let d = path.join(sub);
            out.extend(scan_prism_dir(&d));
            out.extend(scan_curseforge_dir(&d));
        }
        out.extend(scan_modrinth(path));
        // Un profil Modrinth choisi seul : `<racine>/profiles/<profil>`.
        if let (Some(profiles), Some(root)) = (path.parent(), path.parent().and_then(Path::parent)) {
            if profiles.file_name().is_some_and(|n| n == "profiles") {
                out.extend(
                    scan_modrinth(root).into_iter().filter(|d| Path::new(&d.path).file_name() == path.file_name()),
                );
            }
        }
    }
    dedup(out)
}

/// Relit une instance depuis son dossier (la commande d'import ne fait jamais confiance à un objet venu du front).
pub fn load_instance(path: &Path, launcher: Launcher) -> Result<DetectedInstance> {
    if !real_dir(path) {
        return Err(Error::NotFound("dossier de l'instance".into()));
    }
    let found = match launcher {
        Launcher::Prism => read_prism(path),
        Launcher::Curseforge => read_curseforge(path),
        Launcher::Modrinth => path.parent().and_then(Path::parent).and_then(|root| {
            scan_modrinth(root).into_iter().find(|d| Path::new(&d.path).file_name() == path.file_name())
        }),
    };
    found.ok_or_else(|| Error::Invalid("ce dossier n'est pas une instance lisible de ce lanceur".into()))
}

// ---------- Import ----------
