//! Validation des entrées (jetons, loaders, URLs) et filtres de compatibilité.

use super::*;
use crate::types::{Error, Loader, Result};

pub(super) fn invalid(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

// ---------- Validation ----------

pub(super) fn parse_loader(s: Option<&str>) -> Result<Option<Loader>> {
    match s.map(str::trim) {
        None | Some("") | Some("vanilla") => Ok(None),
        Some("fabric") => Ok(Some(Loader::Fabric)),
        Some("quilt") => Ok(Some(Loader::Quilt)),
        Some("forge") => Ok(Some(Loader::Forge)),
        Some("neoforge") => Ok(Some(Loader::NeoForge)),
        Some(o) => Err(invalid(format!("loader inconnu : {o:?}"))),
    }
}

pub(crate) fn safe_token(s: &str, what: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 64
        || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    {
        return Err(invalid(format!("{what} invalide")));
    }
    Ok(())
}

pub(super) fn clean_minecraft(m: Option<&str>) -> Result<Option<String>> {
    match m.map(str::trim).filter(|m| !m.is_empty()) {
        Some(v) => safe_token(v, "version de Minecraft").map(|_| Some(v.to_string())),
        None => Ok(None),
    }
}

pub(super) fn clean_sort(s: Option<&str>) -> Result<Option<&'static str>> {
    match s {
        None | Some("") => Ok(None),
        Some("relevance") => Ok(Some("relevance")),
        Some("downloads") => Ok(Some("downloads")),
        Some("updated") => Ok(Some("updated")),
        Some(o) => Err(invalid(format!("tri inconnu : {o:?}"))),
    }
}

/// Loaders acceptés pour un loader d'instance (Quilt exécute aussi les mods Fabric). Vide : tout.
pub(crate) fn accepted(l: Option<Loader>) -> Vec<&'static str> {
    match l {
        None | Some(Loader::Vanilla) => vec![],
        Some(Loader::Quilt) => vec!["quilt", "fabric"],
        Some(Loader::Fabric) => vec!["fabric"],
        Some(Loader::Forge) => vec!["forge"],
        Some(Loader::NeoForge) => vec!["neoforge"],
    }
}

pub(super) fn loader_ok(loaders: &[String], acc: &[&str]) -> bool {
    acc.is_empty() || loaders.is_empty() || loaders.iter().any(|l| acc.contains(&l.to_ascii_lowercase().as_str()))
}

pub(super) fn mc_ok(versions: &[String], mc: Option<&str>) -> bool {
    mc.is_none_or(|m| versions.is_empty() || versions.iter().any(|v| v == m))
}

/// Loaders envoyés au catalogue pour une recherche. Pour les mods : tous les loaders acceptés
/// (Quilt exécute aussi les mods Fabric, donc OU Quilt/Fabric). Pour les modpacks : le loader
/// exact seulement (le pack crée sa propre instance, rien ne justifie d'élargir).
pub(super) fn search_loaders(kind: BrowseKind, loader: Option<Loader>) -> Vec<&'static str> {
    let mut acc = accepted(loader);
    if kind != BrowseKind::Mod {
        acc.truncate(1); // le loader exact est toujours en tête de `accepted`
    }
    acc
}

/// Filtre loader pour les requêtes serveur : seulement s'il n'y a qu'un loader accepté.
pub(super) fn server_loader(acc: &[&str], l: Option<Loader>) -> Option<Loader> {
    if acc.len() == 1 {
        l
    } else {
        None
    }
}

pub(crate) fn check_url(url: &str, source: BrowseSource, allow_loopback: bool) -> Result<()> {
    let u = url::Url::parse(url).map_err(|_| invalid("URL de téléchargement invalide"))?;
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if u.username() != "" || u.password().is_some() {
        return Err(invalid("URL de téléchargement refusée"));
    }
    let loop_ok = allow_loopback
        && matches!(u.scheme(), "http" | "https")
        && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]");
    if loop_ok {
        return Ok(());
    }
    let hosts = match source {
        BrowseSource::Modrinth => MODRINTH_HOSTS,
        BrowseSource::Curseforge => CURSEFORGE_HOSTS,
    };
    if u.scheme() != "https" || !hosts.contains(&host.as_str()) {
        return Err(invalid(format!("hôte de téléchargement non autorisé ({host})")));
    }
    Ok(())
}

// ---------- Recherche ----------
