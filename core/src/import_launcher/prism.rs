//! Adaptateur Prism / MultiMC.

use super::*;
use crate::types::{Error, Loader, LoaderSpec, Result};
use std::path::{Path, PathBuf};

pub(super) fn prism_game_dir(instance: &Path) -> PathBuf {
    for sub in ["minecraft", ".minecraft"] {
        let p = instance.join(sub);
        if real_dir(&p) {
            return p;
        }
    }
    instance.join("minecraft")
}

/// Valeur d'une clé d'un fichier INI (`instance.cfg`), tolérant au BOM et aux fins de ligne Windows.
pub(super) fn ini_value(text: &str, key: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// Lit une instance Prism / MultiMC : `instance.cfg` + `mmc-pack.json`.
pub(super) fn read_prism(dir: &Path) -> Option<DetectedInstance> {
    let cfg = String::from_utf8_lossy(&read_limited(&dir.join("instance.cfg"), MAX_META_BYTES)?).into_owned();
    let pack = read_json(&dir.join("mmc-pack.json"))?;
    let comps = pack.get("components")?.as_array()?;
    let version_of = |uid: &str| {
        comps.iter().find(|c| str_of(c, "uid") == Some(uid)).and_then(|c| str_of(c, "version")).map(str::to_string)
    };
    let minecraft = version_of("net.minecraft")?;
    let loader = prism_loader(&version_of, &minecraft);
    let name = ini_value(&cfg, "name")
        .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let game = prism_game_dir(dir);
    Some(finish(Launcher::Prism, name, dir, &game, minecraft, loader))
}

pub(super) fn prism_loader(version_of: &dyn Fn(&str) -> Option<String>, minecraft: &str) -> Result<LoaderSpec> {
    for (uid, loader) in [
        ("net.neoforged", Loader::NeoForge),
        ("net.fabricmc.fabric-loader", Loader::Fabric),
        ("org.quiltmc.quilt-loader", Loader::Quilt),
        ("net.minecraftforge", Loader::Forge),
    ] {
        if let Some(v) = version_of(uid) {
            let name = match loader {
                Loader::NeoForge => "neoforge",
                Loader::Fabric => "fabric",
                Loader::Quilt => "quilt",
                _ => "forge",
            };
            return loader_from_name(name, &v, minecraft);
        }
    }
    for (uid, label) in
        [("com.mumfrey.liteloader", "LiteLoader"), ("net.legacyfabric.legacy-fabric-loader", "Legacy Fabric")]
    {
        if version_of(uid).is_some() {
            return Err(Error::Invalid(format!("le loader « {label} » n'est pas géré par Cubelink")));
        }
    }
    Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() })
}

// ---------- CurseForge App ----------
