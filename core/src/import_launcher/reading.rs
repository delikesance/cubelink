//! Lecture défensive des fichiers sources et des métadonnées de loader.

use super::*;
use crate::types::{Error, Loader, LoaderSpec, Result};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

pub(super) fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut buf = Vec::new();
    File::open(path).ok()?.take(max).read_to_end(&mut buf).ok()?;
    Some(buf)
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&read_limited(path, MAX_META_BYTES)?).ok()
}

pub(super) fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

pub(super) fn real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// Sous-dossiers directs (sans suivre les liens symboliques ni les dossiers cachés), triés.
pub(super) fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.file_name() != "_LAUNCHER_TEMP")
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

pub(super) fn is_jar(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".jar") || l.ends_with(".jar.disabled")
}

pub(super) fn count_mods(game: &Path) -> u32 {
    let Ok(rd) = fs::read_dir(game.join("mods")) else { return 0 };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter(|e| is_jar(&e.file_name().to_string_lossy()))
        .count() as u32
}

pub(super) fn has_saves(game: &Path) -> bool {
    !subdirs(&game.join("saves")).is_empty()
}

pub(super) fn finish(
    launcher: Launcher,
    name: String,
    dir: &Path,
    game: &Path,
    minecraft: String,
    loader: Result<LoaderSpec>,
) -> DetectedInstance {
    let (loader, unsupported) = match loader {
        Ok(l) => (l, None),
        Err(e) => (LoaderSpec { loader: Loader::Vanilla, version: String::new() }, Some(e.to_string())),
    };
    DetectedInstance {
        launcher,
        name,
        path: dir.display().to_string(),
        minecraft,
        loader,
        mod_count: count_mods(game),
        has_saves: has_saves(game),
        unsupported,
    }
}

/// Retire un préfixe `<minecraft>-` de la version d'un loader (Forge ancien : `1.12.2-14.23.5.2860`).
pub(super) fn strip_mc(version: &str, minecraft: &str) -> String {
    let v = version.trim();
    v.strip_prefix(&format!("{minecraft}-")).unwrap_or(v).to_string()
}

pub(super) fn loader_from_name(name: &str, version: &str, minecraft: &str) -> Result<LoaderSpec> {
    let loader = match name.trim().to_ascii_lowercase().as_str() {
        "" | "vanilla" => return Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        "forge" => Loader::Forge,
        "neoforge" => Loader::NeoForge,
        "fabric" => Loader::Fabric,
        "quilt" => Loader::Quilt,
        other => return Err(Error::Invalid(format!("le loader « {other} » n'est pas géré par Cubelink"))),
    };
    let version = strip_mc(version, minecraft);
    if !version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')) {
        return Err(Error::Invalid("version du loader illisible".into()));
    }
    Ok(LoaderSpec { loader, version })
}

// ---------- Prism / MultiMC ----------
