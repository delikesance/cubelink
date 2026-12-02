//! Adaptateur de la CurseForge App.

use super::*;
use crate::types::{Error, Loader, LoaderSpec, Result};
use std::path::Path;

/// `baseModLoader.name` : « forge-47.2.0 », « neoforge-21.1.77 », « fabric-0.16.5-1.21.1 » (Fabric et Quilt ajoutent
/// le Minecraft à la fin).
pub(super) fn cf_loader(id: &str, forge_version: Option<&str>, minecraft: &str) -> Result<LoaderSpec> {
    let (name, rest) = id.split_once('-').unwrap_or((id, ""));
    let version = match name.to_ascii_lowercase().as_str() {
        "vanilla" => return Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        "fabric" | "quilt" => rest.split('-').next().unwrap_or(""),
        "forge" => forge_version.unwrap_or(rest),
        _ => rest,
    };
    if version.is_empty() {
        return Err(Error::Invalid(format!("loader CurseForge invalide : {id:?}")));
    }
    loader_from_name(name, version, minecraft)
}

pub(super) fn read_curseforge(dir: &Path) -> Option<DetectedInstance> {
    let j = read_json(&dir.join("minecraftinstance.json"))?;
    let base = j.get("baseModLoader").filter(|v| v.is_object());
    let minecraft = str_of(&j, "gameVersion").or_else(|| base.and_then(|b| str_of(b, "minecraftVersion")))?.to_string();
    let loader = match base.and_then(|b| str_of(b, "name")) {
        None => Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        Some(id) => cf_loader(id, base.and_then(|b| str_of(b, "forgeVersion")), &minecraft),
    };
    let name =
        str_of(&j, "name").map(str::to_string).or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(finish(Launcher::Curseforge, name, dir, dir, minecraft, loader))
}

// ---------- Modrinth App ----------
