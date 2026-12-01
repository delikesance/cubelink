//! Analyse des formats Fabric, Quilt, Forge / NeoForge et mcmod.info.

use super::*;
use serde_json::Value;

pub(super) fn clean_version(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty() && !s.contains("${")).then(|| s.to_string())
}

/// Plage Fabric / Quilt : chaîne, ou tableau de chaînes (OU).
pub(super) fn range_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Array(a) => {
            let parts: Vec<&str> = a.iter().filter_map(|x| x.as_str()).map(str::trim).collect();
            if parts.is_empty() {
                "*".into()
            } else {
                parts.join(" || ")
            }
        }
        _ => "*".into(),
    }
}

pub(super) fn provides_of(v: Option<&Value>) -> Vec<(String, Option<String>)> {
    v.and_then(|p| p.as_array())
        .into_iter()
        .flatten()
        .filter_map(|p| match p {
            Value::String(s) => Some((s.clone(), None)),
            Value::Object(_) => Some((p.get("id")?.as_str()?.to_string(), clean_version(p.get("version")))),
            _ => None,
        })
        .collect()
}

pub(super) fn fabric_deps(v: &Value, key: &str, kind: DepKind, out: &mut Vec<Dep>) {
    if let Some(o) = v.get(key).and_then(|d| d.as_object()) {
        for (id, r) in o {
            out.push(Dep { id: id.clone(), range: range_of(r), kind, side: String::new() });
        }
    }
}

pub(super) fn parse_fabric(v: &Value) -> Option<ModMeta> {
    let id = v.get("id")?.as_str()?.to_string();
    let mut deps = Vec::new();
    fabric_deps(v, "depends", DepKind::Required, &mut deps);
    fabric_deps(v, "breaks", DepKind::Breaks, &mut deps);
    fabric_deps(v, "conflicts", DepKind::Conflicts, &mut deps);
    Some(ModMeta {
        name: v.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(String::from),
        version: clean_version(v.get("version")),
        kind: LoaderKind::Fabric,
        provides: provides_of(v.get("provides")),
        deps,
        id,
    })
}

pub(super) fn quilt_deps(list: Option<&Value>, kind: DepKind, out: &mut Vec<Dep>) {
    for d in list.and_then(|l| l.as_array()).into_iter().flatten() {
        match d {
            Value::String(id) => out.push(Dep { id: id.clone(), range: "*".into(), kind, side: String::new() }),
            Value::Object(o) => {
                if o.get("optional").and_then(|b| b.as_bool()) == Some(true) || o.contains_key("unless") {
                    continue;
                }
                let Some(id) = o.get("id").and_then(|i| i.as_str()) else { continue };
                let range = match o.get("versions") {
                    Some(r @ (Value::String(_) | Value::Array(_))) => range_of(r),
                    _ => "*".into(),
                };
                out.push(Dep { id: id.to_string(), range, kind, side: String::new() });
            }
            _ => {}
        }
    }
}

pub(super) fn parse_quilt(v: &Value) -> Option<ModMeta> {
    let q = v.get("quilt_loader")?;
    let id = q.get("id")?.as_str()?.to_string();
    let mut deps = Vec::new();
    quilt_deps(q.get("depends"), DepKind::Required, &mut deps);
    quilt_deps(q.get("breaks"), DepKind::Breaks, &mut deps);
    Some(ModMeta {
        name: q.pointer("/metadata/name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(String::from),
        version: clean_version(q.get("version")),
        kind: LoaderKind::Quilt,
        provides: provides_of(q.get("provides")),
        deps,
        id,
    })
}

pub(super) fn parse_mcmod(v: &Value) -> Vec<ModMeta> {
    let list = v.as_array().or_else(|| v.get("modList").and_then(|l| l.as_array()));
    list.into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("modid")?.as_str()?.to_string();
            Some(ModMeta {
                name: m.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(String::from),
                version: clean_version(m.get("version")),
                kind: LoaderKind::Legacy,
                provides: Vec::new(),
                deps: Vec::new(),
                id,
            })
        })
        .collect()
}

pub(super) fn toml_version(v: Option<&toml::Value>, manifest: Option<&str>) -> Option<String> {
    let s = v?.as_str()?.trim();
    if s == "${file.jarVersion}" {
        return manifest.map(String::from);
    }
    (!s.is_empty() && !s.contains("${")).then(|| s.to_string())
}

pub(super) fn parse_toml(text: &str, kind: LoaderKind, manifest: Option<&str>) -> Vec<ModMeta> {
    let Ok(doc) = text.parse::<toml::Table>() else { return Vec::new() };
    let mut out: Vec<ModMeta> = doc
        .get("mods")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("modId")?.as_str()?.trim().to_string();
            (!id.is_empty()).then(|| ModMeta {
                name: m
                    .get("displayName")
                    .and_then(|n| n.as_str())
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(String::from),
                version: toml_version(m.get("version"), manifest),
                kind,
                provides: Vec::new(),
                deps: Vec::new(),
                id,
            })
        })
        .collect();
    if let Some(deps) = doc.get("dependencies").and_then(|d| d.as_table()) {
        for (owner, list) in deps {
            let Some(m) = out.iter_mut().find(|m| &m.id == owner) else { continue };
            for d in list.as_array().into_iter().flatten() {
                let Some(id) = d.get("modId").and_then(|i| i.as_str()) else { continue };
                let ty = d.get("type").and_then(|t| t.as_str()).map(str::to_ascii_lowercase);
                let dep_kind = match ty.as_deref() {
                    Some("required") => DepKind::Required,
                    Some("incompatible") => DepKind::Incompatible,
                    Some("discouraged") => DepKind::Conflicts,
                    Some(_) => continue,
                    None => match d.get("mandatory").and_then(|b| b.as_bool()) {
                        Some(true) => DepKind::Required,
                        Some(false) => continue,
                        None if kind == LoaderKind::NeoForge => DepKind::Required,
                        None => continue,
                    },
                };
                m.deps.push(Dep {
                    id: id.to_string(),
                    range: d.get("versionRange").and_then(|r| r.as_str()).unwrap_or("").trim().to_string(),
                    kind: dep_kind,
                    side: d.get("side").and_then(|s| s.as_str()).unwrap_or("").to_ascii_uppercase(),
                });
            }
        }
    }
    out
}
