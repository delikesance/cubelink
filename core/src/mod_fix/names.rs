//! Noms, versions et libellés des mods : petites fonctions de normalisation.

use super::*;

pub(super) fn invalid(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

pub(super) fn loader_str(l: Loader) -> &'static str {
    match l {
        Loader::Vanilla => "vanilla",
        Loader::NeoForge => "neoforge",
        Loader::Fabric => "fabric",
        Loader::Quilt => "quilt",
        Loader::Forge => "forge",
    }
}

pub(super) fn source_label(s: BrowseSource) -> &'static str {
    match s {
        BrowseSource::Modrinth => "Modrinth",
        BrowseSource::Curseforge => "CurseForge",
    }
}

pub(super) fn norm_slug(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('_', "-")
}

pub(super) fn base_name(file: &str) -> &str {
    file.strip_suffix(".disabled").unwrap_or(file)
}

/// Mod principal d'un jar pour ce loader : (id, nom, version).
pub(super) fn main_mod(meta: &JarMeta, loader: &str) -> Option<(String, String, Option<String>)> {
    let sel = mod_check::selected(meta, loader);
    let m = sel.first().copied().or_else(|| meta.mods.first())?;
    Some((m.id.clone(), m.name.clone().unwrap_or_else(|| m.id.clone()), m.version.clone()))
}

pub(super) fn clean_version(v: Option<&str>) -> Option<String> {
    v.map(str::trim).filter(|v| !v.is_empty() && !v.contains('$')).map(str::to_string)
}

pub(super) fn join_names(names: &[String]) -> String {
    let mut seen = Vec::new();
    for n in names {
        if !seen.contains(n) {
            seen.push(n.clone());
        }
    }
    let shown: Vec<String> = seen.iter().take(3).cloned().collect();
    let mut s = shown.join(", ");
    if seen.len() > 3 {
        s.push_str(&format!(" et {} autres", seen.len() - 3));
    }
    s
}
