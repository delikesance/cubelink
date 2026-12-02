//! Tâche M2 : résolution des libraries d'un JSON de version Mojang selon l'OS et l'architecture.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::types::{Error, Result};

const MOJANG_LIBS_URL: &str = "https://libraries.minecraft.net/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Osx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Arm64,
    X86,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Osx
        } else {
            Os::Linux
        }
    }

    /// Nom utilisé par Mojang (`os.name`, clés de `natives`).
    pub fn mojang_name(self) -> &'static str {
        match self {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Osx => "osx",
        }
    }
}

impl Arch {
    pub fn current() -> Arch {
        if cfg!(target_arch = "aarch64") {
            Arch::Arm64
        } else if cfg!(target_arch = "x86") {
            Arch::X86
        } else {
            Arch::X86_64
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub name: String,
    /// Chemin relatif sous le dossier `libraries` (séparateur `/`).
    pub path: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    pub is_native: bool,
    pub extract_excludes: Vec<String>,
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(format!("library : {}", msg.into()))
}

/// `"org.lwjgl:lwjgl:3.3.3:natives-windows"` → `org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar`.
pub fn maven_path(name: &str) -> Result<String> {
    let (coords, ext) = match name.split_once('@') {
        Some((c, e)) => (c, e),
        None => (name, "jar"),
    };
    let parts: Vec<&str> = coords.split(':').collect();
    if !(3..=4).contains(&parts.len()) || parts.iter().any(|p| p.is_empty()) || ext.is_empty() {
        return Err(invalid(format!("nom Maven invalide « {name} »")));
    }
    let (group, artifact, version) = (parts[0], parts[1], parts[2]);
    let file = match parts.get(3) {
        Some(c) => format!("{artifact}-{version}-{c}.{ext}"),
        None => format!("{artifact}-{version}.{ext}"),
    };
    Ok(format!("{}/{artifact}/{version}/{file}", group.replace('.', "/")))
}

fn rule_applies(rule: &Value, os: Os, arch: Arch) -> bool {
    // Les `features` dépendent du lanceur : règle non satisfaite.
    if rule.get("features").is_some() {
        return false;
    }
    let Some(o) = rule.get("os") else { return true };
    if let Some(n) = o.get("name").and_then(Value::as_str) {
        if n != os.mojang_name() {
            return false;
        }
    }
    if let Some(a) = o.get("arch").and_then(Value::as_str) {
        let ok = match a {
            "x86" | "i386" | "i686" => arch == Arch::X86,
            "x86_64" | "amd64" => arch == Arch::X86_64,
            "arm64" | "aarch64" => arch == Arch::Arm64,
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    // `os.version` (regex) ignoré.
    true
}

fn rules_allow(rules: Option<&Value>, os: Os, arch: Arch) -> Result<bool> {
    let Some(rules) = rules else { return Ok(true) };
    let rules = rules.as_array().ok_or_else(|| invalid("`rules` n'est pas un tableau"))?;
    if rules.is_empty() {
        return Ok(true);
    }
    let mut allowed = false;
    for rule in rules {
        let action = rule.get("action").and_then(Value::as_str).ok_or_else(|| invalid("règle sans `action`"))?;
        let value = match action {
            "allow" => true,
            "deny" | "disallow" => false,
            other => return Err(invalid(format!("action de règle inconnue « {other} »"))),
        };
        if rule_applies(rule, os, arch) {
            allowed = value;
        }
    }
    Ok(allowed)
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn from_download(name: &str, dl: &Value, is_native: bool, excludes: &[String]) -> Result<Library> {
    let path = match str_field(dl, "path") {
        Some(p) => p,
        None => maven_path(name)?,
    };
    let url = match str_field(dl, "url") {
        Some(u) if !u.is_empty() => u,
        _ => format!("{MOJANG_LIBS_URL}{path}"),
    };
    Ok(Library {
        name: name.to_owned(),
        path,
        url,
        sha1: str_field(dl, "sha1"),
        size: dl.get("size").and_then(Value::as_u64),
        is_native,
        extract_excludes: excludes.to_vec(),
    })
}

fn resolve_one(entry: &Value, os: Os, arch: Arch) -> Result<Option<Library>> {
    if !entry.is_object() {
        return Err(invalid("entrée non objet"));
    }
    let name = entry.get("name").and_then(Value::as_str).ok_or_else(|| invalid("champ `name` manquant"))?;
    if !rules_allow(entry.get("rules"), os, arch)? {
        return Ok(None);
    }

    if let Some(natives) = entry.get("natives") {
        let natives = natives.as_object().ok_or_else(|| invalid("`natives` invalide"))?;
        let Some(classifier) = natives.get(os.mojang_name()).and_then(Value::as_str) else {
            return Ok(None);
        };
        let bits = if arch == Arch::X86 { "32" } else { "64" };
        let classifier = classifier.replace("${arch}", bits);
        let excludes: Vec<String> = entry
            .pointer("/extract/exclude")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let dl = entry.get("downloads").and_then(|d| d.get("classifiers")).and_then(|c| c.get(&classifier));
        let lib = match dl {
            Some(dl) => from_download(name, dl, true, &excludes)?,
            None => {
                let path = maven_path(&format!("{name}:{classifier}"))?;
                let url = format!("{MOJANG_LIBS_URL}{path}");
                Library {
                    name: name.to_owned(),
                    path,
                    url,
                    sha1: None,
                    size: None,
                    is_native: true,
                    extract_excludes: excludes,
                }
            }
        };
        return Ok(Some(lib));
    }

    let lib = match entry.pointer("/downloads/artifact") {
        Some(a) => from_download(name, a, false, &[])?,
        None => {
            // Format ancien : `name` seul, éventuellement avec `url` de dépôt Maven.
            let path = maven_path(name)?;
            let base = match str_field(entry, "url") {
                Some(u) if !u.is_empty() => {
                    if u.ends_with('/') {
                        u
                    } else {
                        format!("{u}/")
                    }
                }
                _ => MOJANG_LIBS_URL.to_owned(),
            };
            Library {
                name: name.to_owned(),
                url: format!("{base}{path}"),
                path,
                sha1: None,
                size: None,
                is_native: false,
                extract_excludes: vec![],
            }
        }
    };
    Ok(Some(lib))
}

pub fn resolve(libraries: &[Value], os: Os, arch: Arch) -> Result<Vec<Library>> {
    let mut out = Vec::new();
    for entry in libraries {
        if let Some(lib) = resolve_one(entry, os, arch)? {
            out.push(lib);
        }
    }
    Ok(out)
}

/// Chemins du classpath (natives exclues).
pub fn classpath(libs: &[Library], libs_dir: &Path) -> Vec<PathBuf> {
    libs.iter().filter(|l| !l.is_native).map(|l| libs_dir.join(&l.path)).collect()
}

#[cfg(test)]
mod tests;
