//! Vérification hors ligne des mods d'une instance : dépendances manquantes ou trop anciennes, incompatibilités,
//! mauvaise version de Minecraft, mauvais loader, doublons. Seuls les jars activés comptent (`.jar.disabled` ignoré).
//!
//! Règle d'or : dans le doute, ne rien signaler (versions inconnues, plages illisibles, loaders proches).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::mod_meta::{jar_meta, DepKind, JarMeta, LoaderKind, ModMeta};
use crate::mods;
use crate::types::Result;
use crate::version_range::{self as vr, Flavor};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
pub struct ModIssue {
    /// Nom du fichier jar concerné, tel que listé par `mods::list`.
    pub file: String,
    pub mod_name: String,
    /// "missing_dep" | "incompatible" | "wrong_minecraft" | "wrong_loader" | "duplicate"
    pub kind: String,
    /// "error" | "warning"
    pub severity: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
pub struct ModCheck {
    pub issues: Vec<ModIssue>,
    /// Nombre de jars activés analysés.
    pub checked: u32,
}

/// Ids fournis par le jeu ou le loader : jamais signalés absents, versions non vérifiées.
pub(crate) const BUILTIN_IDS: &[&str] = &[
    "minecraft",
    "java",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "quilt_base",
    "forge",
    "neoforge",
    "fml",
    "javafml",
    "lowcodefml",
];

pub(crate) struct Prov {
    pub(crate) file: String,
    pub(crate) name: String,
    pub(crate) version: Option<String>,
}

pub(crate) type Index = HashMap<String, Vec<Prov>>;

/// Détail interne d'un `missing_dep` (clé : fichier + message du problème), utilisé par `mod_fix`.
#[derive(Debug, Clone)]
pub(crate) struct DepDetail {
    pub(crate) id: String,
    pub(crate) range: String,
    pub(crate) flavor: Flavor,
    /// Fichier du fournisseur trop ancien ; `None` si la dépendance est absente.
    pub(crate) provider: Option<String>,
}

pub(crate) type Details = HashMap<(String, String), DepDetail>;

/// Résultat de `check` avec les jars lus et les détails des dépendances en défaut.
pub(crate) struct Detailed {
    pub(crate) check: ModCheck,
    pub(crate) jars: Vec<(String, Arc<JarMeta>)>,
    pub(crate) details: Details,
}

/// Analyse les mods activés de `game_dir/mods` pour une instance `minecraft` + `loader` (fabric, quilt, forge, neoforge, vanilla).
pub fn check(game_dir: &Path, minecraft: &str, loader: &str) -> Result<ModCheck> {
    Ok(check_detailed(game_dir, minecraft, loader)?.check)
}

pub(crate) fn check_detailed(game_dir: &Path, minecraft: &str, loader: &str) -> Result<Detailed> {
    let entries = mods::list(game_dir)?;
    let dir = game_dir.join("mods");
    let mut jars = Vec::new();
    let mut checked = 0u32;
    for e in entries.iter().filter(|e| e.enabled) {
        checked += 1;
        if let Some(m) = jar_meta(&dir.join(&e.file)) {
            jars.push((e.file.clone(), m));
        }
    }
    let (issues, details) = analyze(&jars, minecraft, loader);
    Ok(Detailed { check: ModCheck { issues, checked }, jars, details })
}

fn push(
    out: &mut Vec<ModIssue>,
    file: &str,
    name: &str,
    kind: &str,
    severity: &str,
    message: String,
    related: Option<String>,
) {
    let issue = ModIssue {
        file: file.to_string(),
        mod_name: name.to_string(),
        kind: kind.into(),
        severity: severity.into(),
        message,
        related,
    };
    if !out.contains(&issue) {
        out.push(issue);
    }
}

/// Mods du jar qui servent à la vérification pour ce loader (un jar multi-loader suit le descripteur du loader).
pub(crate) fn selected<'a>(meta: &'a JarMeta, loader: &str) -> Vec<&'a ModMeta> {
    let order: &[LoaderKind] = match loader {
        "fabric" => &[LoaderKind::Fabric],
        "quilt" => &[LoaderKind::Quilt, LoaderKind::Fabric],
        "neoforge" => &[LoaderKind::NeoForge, LoaderKind::Forge],
        "forge" => &[LoaderKind::Forge],
        _ => &[],
    };
    for k in order {
        let v: Vec<&ModMeta> = meta.mods.iter().filter(|m| m.kind == *k).collect();
        if !v.is_empty() {
            return v;
        }
    }
    Vec::new()
}

fn display_name(meta: &JarMeta, sel: &[&ModMeta], file: &str) -> String {
    let m = sel.first().copied().or_else(|| meta.mods.first());
    m.map(|m| m.name.clone().unwrap_or_else(|| m.id.clone())).unwrap_or_else(|| file.to_string())
}

fn wrong_loader(meta: &JarMeta, loader: &str, has_connector: bool) -> Option<(&'static str, &'static str)> {
    let modern_forge = meta.has_forge || meta.has_neoforge;
    let fabricish = meta.has_fabric || meta.has_quilt;
    let (found, target) = match loader {
        "fabric" if modern_forge && !fabricish => (
            if meta.has_forge && meta.has_neoforge {
                "Forge/NeoForge"
            } else if meta.has_neoforge {
                "NeoForge"
            } else {
                "Forge"
            },
            "Fabric",
        ),
        "fabric" if meta.has_quilt && !meta.has_fabric && !modern_forge && !meta.has_legacy => ("Quilt", "Fabric"),
        "quilt" if modern_forge && !fabricish => (
            if meta.has_forge && meta.has_neoforge {
                "Forge/NeoForge"
            } else if meta.has_neoforge {
                "NeoForge"
            } else {
                "Forge"
            },
            "Quilt",
        ),
        "forge" | "neoforge" if fabricish && !modern_forge && !meta.has_legacy && !has_connector => (
            if meta.has_fabric && meta.has_quilt {
                "Fabric/Quilt"
            } else if meta.has_quilt {
                "Quilt"
            } else {
                "Fabric"
            },
            if loader == "forge" { "Forge" } else { "NeoForge" },
        ),
        _ => return None,
    };
    Some((found, target))
}

pub(crate) fn build_index(jars: &[(String, Arc<JarMeta>)]) -> Index {
    let mut idx: Index = HashMap::new();
    for (file, meta) in jars {
        for m in &meta.mods {
            let name = m.name.clone().unwrap_or_else(|| m.id.clone());
            idx.entry(m.id.clone()).or_default().push(Prov {
                file: file.clone(),
                name: name.clone(),
                version: m.version.clone(),
            });
            for (p, pv) in &m.provides {
                idx.entry(p.clone()).or_default().push(Prov {
                    file: file.clone(),
                    name: name.clone(),
                    version: pv.clone().or_else(|| m.version.clone()),
                });
            }
        }
        for (id, v) in &meta.nested {
            idx.entry(id.clone()).or_default().push(Prov { file: file.clone(), name: id.clone(), version: v.clone() });
        }
    }
    idx
}

fn range_text(range: &str, flavor: Flavor) -> String {
    if vr::is_any(range) {
        String::new()
    } else {
        vr::describe(range, flavor)
    }
}

pub(crate) fn analyze(jars: &[(String, Arc<JarMeta>)], minecraft: &str, loader: &str) -> (Vec<ModIssue>, Details) {
    let loader = loader.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut details = Details::new();
    if !matches!(loader.as_str(), "fabric" | "quilt" | "forge" | "neoforge") {
        return (out, details);
    }
    let mut jars: Vec<(String, Arc<JarMeta>)> = jars.to_vec();
    jars.sort_by_key(|(f, _)| f.to_ascii_lowercase());
    let idx = build_index(&jars);
    let has_connector = idx.contains_key("connector");
    // MixinExtras est intégré à Fabric / Quilt (Fabric Loader) et à NeoForge depuis 1.20.4.
    let mixinextras_builtin = loader != "forge"
        && (loader != "neoforge" || vr::compare(minecraft, "1.20.4").is_some_and(|o| o != std::cmp::Ordering::Less));

    for (file, meta) in &jars {
        let sel = selected(meta, &loader);
        let name = display_name(meta, &sel, file);
        if let Some((found, target)) = wrong_loader(meta, &loader, has_connector) {
            push(
                &mut out,
                file,
                &name,
                "wrong_loader",
                "error",
                format!("Mod pour {found}, ce pack utilise {target}."),
                None,
            );
            continue;
        }
        for m in &sel {
            let flavor = m.flavor();
            for dep in &m.deps {
                if dep.side == "SERVER" {
                    continue;
                }
                let id = dep.id.as_str();
                if id == "minecraft" {
                    let bad = match dep.kind {
                        // Forge / NeoForge ne bloquent pas le lancement quand la borne est dans la même famille (`[1.21,1.21.1)` en 1.21.1).
                        DepKind::Required => {
                            vr::matches(&dep.range, minecraft, flavor) == Some(false)
                                && (flavor == Flavor::Fabric || !vr::same_family(&dep.range, minecraft))
                        }
                        DepKind::Breaks | DepKind::Incompatible => {
                            !vr::is_any(&dep.range) && vr::matches(&dep.range, minecraft, flavor) == Some(true)
                        }
                        DepKind::Conflicts => false,
                    };
                    if bad {
                        let msg = if dep.kind == DepKind::Required {
                            format!(
                                "Fait pour Minecraft {}, ce pack est en {minecraft}.",
                                range_text(&dep.range, flavor)
                            )
                        } else {
                            format!("Incompatible avec Minecraft {minecraft}.")
                        };
                        push(&mut out, file, &name, "wrong_minecraft", "error", msg, None);
                    }
                    continue;
                }
                if BUILTIN_IDS.contains(&id) || (id == "mixinextras" && mixinextras_builtin) {
                    continue;
                }
                match dep.kind {
                    DepKind::Required => {
                        check_required(&mut out, &mut details, &idx, file, &name, dep, flavor, &loader)
                    }
                    kind => {
                        let (k, sev, text) = match kind {
                            DepKind::Conflicts => ("incompatible", "warning", "Déconseillé avec"),
                            _ => ("incompatible", "error", "Incompatible avec"),
                        };
                        for p in idx.get(id).into_iter().flatten().filter(|p| &p.file != file) {
                            let hit = if vr::is_any(&dep.range) {
                                Some(true)
                            } else {
                                p.version.as_deref().and_then(|v| vr::matches(&dep.range, v, flavor))
                            };
                            if hit == Some(true) {
                                push(
                                    &mut out,
                                    file,
                                    &name,
                                    k,
                                    sev,
                                    format!("{text} {}.", p.name),
                                    Some(p.file.clone()),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // Doublons : même id à la racine de deux jars activés. Le premier par ordre de nom est la référence.
    let mut by_id: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (file, meta) in &jars {
        let sel = selected(meta, &loader);
        let name = display_name(meta, &sel, file);
        let ids: BTreeSet<&str> = sel.iter().map(|m| m.id.as_str()).filter(|i| !BUILTIN_IDS.contains(i)).collect();
        for id in ids {
            by_id.entry(id.to_string()).or_default().push((file.clone(), name.clone()));
        }
    }
    for files in by_id.values().filter(|f| f.len() > 1) {
        for (f, n) in &files[1..] {
            push(
                &mut out,
                f,
                n,
                "duplicate",
                "error",
                format!("Déjà présent : {}.", files[0].0),
                Some(files[0].0.clone()),
            );
        }
    }

    out.sort_by(|a, b| {
        let rank = |i: &ModIssue| u8::from(i.severity != "error");
        (rank(a), a.mod_name.to_lowercase(), &a.file, &a.message).cmp(&(
            rank(b),
            b.mod_name.to_lowercase(),
            &b.file,
            &b.message,
        ))
    });
    (out, details)
}

#[allow(clippy::too_many_arguments)]
fn check_required(
    out: &mut Vec<ModIssue>,
    details: &mut Details,
    idx: &Index,
    file: &str,
    name: &str,
    dep: &crate::mod_meta::Dep,
    flavor: Flavor,
    loader: &str,
) {
    let id = dep.id.as_str();
    let provs = idx.get(id);
    let Some(provs) = provs.filter(|p| !p.is_empty()) else {
        // Quilt fait tourner les mods Fabric via Quilted Fabric API : ses modules `fabric-*` n'ont pas toujours un id identique.
        if loader == "quilt" && id.starts_with("fabric") && idx.keys().any(|k| k.starts_with("quilted_fabric_api")) {
            return;
        }
        let rt = range_text(&dep.range, flavor);
        let msg =
            if rt.is_empty() { format!("Requiert {id} (absent).") } else { format!("Requiert {id} {rt} (absent).") };
        details.insert(
            (file.to_string(), msg.clone()),
            DepDetail { id: id.to_string(), range: dep.range.clone(), flavor, provider: None },
        );
        push(out, file, name, "missing_dep", "error", msg, None);
        return;
    };
    if vr::is_any(&dep.range) {
        return;
    }
    let results: Vec<Option<bool>> =
        provs.iter().map(|p| p.version.as_deref().and_then(|v| vr::matches(&dep.range, v, flavor))).collect();
    if results.iter().any(|r| *r != Some(false)) {
        return; // au moins un fournisseur convient ou est indécidable
    }
    let p = &provs[0];
    let v = p.version.as_deref().unwrap_or("?");
    let related = (p.file != file).then(|| p.file.clone());
    let msg = format!("Requiert {} {}, version installée : {v}.", p.name, range_text(&dep.range, flavor));
    details.insert(
        (file.to_string(), msg.clone()),
        DepDetail { id: id.to_string(), range: dep.range.clone(), flavor, provider: Some(p.file.clone()) },
    );
    push(out, file, name, "missing_dep", "error", msg, related);
}

#[cfg(test)]
mod tests;
