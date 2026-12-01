//! Lecture du zip du jar et de ses jars imbriqués.

use super::*;
use serde_json::Value;
use std::io::{Cursor, Read, Seek};
use std::path::Path;

pub(super) fn read_jar(path: &Path) -> Option<JarMeta> {
    let f = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(f)).ok()?;
    let mut budget = MAX_NESTED_JARS;
    Some(scan(&mut zip, NESTED_DEPTH, &mut budget))
}

pub(super) fn read_entry<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str, max: u64) -> Option<Vec<u8>> {
    let name = name.trim_start_matches('/');
    if name.is_empty() || name.contains("..") {
        return None;
    }
    let f = zip.by_name(name).ok()?;
    if f.size() > max {
        return None;
    }
    let mut buf = Vec::with_capacity(f.size() as usize);
    f.take(max + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= max).then_some(buf)
}

pub(super) fn manifest_version(zip: &mut zip::ZipArchive<impl Read + Seek>) -> Option<String> {
    let b = read_entry(zip, "META-INF/MANIFEST.MF", MAX_META_BYTES)?;
    let text = String::from_utf8_lossy(&b);
    text.lines().find_map(|l| {
        let v = l.strip_prefix("Implementation-Version:")?.trim();
        (!v.is_empty()).then(|| v.to_string())
    })
}

pub(super) fn scan<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, depth: u32, budget: &mut u32) -> JarMeta {
    let mut jm = JarMeta::default();
    let mut nested_paths: Vec<(String, Option<Nested>)> = Vec::new();
    read_formats(zip, &mut jm, &mut nested_paths);
    if depth == 0 {
        return jm;
    }
    add_nested(zip, &mut jm, nested_paths, depth, budget);
    jm
}

/// Lit les fichiers de métadonnées de chaque format et relève les chemins de jars imbriqués.
fn read_formats<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    jm: &mut JarMeta,
    nested_paths: &mut Vec<(String, Option<Nested>)>,
) {
    if let Some(b) = read_entry(zip, "fabric.mod.json", MAX_META_BYTES) {
        jm.has_fabric = true;
        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
            if let Some(m) = parse_fabric(&v) {
                jm.mods.push(m);
            }
            for j in v.get("jars").and_then(|j| j.as_array()).into_iter().flatten() {
                if let Some(f) = j.get("file").and_then(|f| f.as_str()) {
                    nested_paths.push((f.to_string(), None));
                }
            }
        }
    }
    if let Some(b) = read_entry(zip, "quilt.mod.json", MAX_META_BYTES) {
        jm.has_quilt = true;
        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
            if let Some(m) = parse_quilt(&v) {
                jm.mods.push(m);
            }
            for j in v.pointer("/quilt_loader/jars").and_then(|j| j.as_array()).into_iter().flatten() {
                if let Some(f) = j.as_str() {
                    nested_paths.push((f.to_string(), None));
                }
            }
        }
    }
    let mf = manifest_version(zip);
    if let Some(b) = read_entry(zip, "META-INF/neoforge.mods.toml", MAX_META_BYTES) {
        jm.has_neoforge = true;
        jm.mods.extend(parse_toml(&String::from_utf8_lossy(&b), LoaderKind::NeoForge, mf.as_deref()));
    }
    if let Some(b) = read_entry(zip, "META-INF/mods.toml", MAX_META_BYTES) {
        jm.has_forge = true;
        jm.mods.extend(parse_toml(&String::from_utf8_lossy(&b), LoaderKind::Forge, mf.as_deref()));
    }
    if let Some(b) = read_entry(zip, "mcmod.info", MAX_META_BYTES) {
        jm.has_legacy = true;
        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
            jm.mods.extend(parse_mcmod(&v));
        }
    }
    if let Some(b) = read_entry(zip, "META-INF/jarjar/metadata.json", MAX_META_BYTES) {
        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
            for j in v.get("jars").and_then(|j| j.as_array()).into_iter().flatten() {
                let Some(path) = j.get("path").and_then(|p| p.as_str()) else { continue };
                let artifact = j.pointer("/identifier/artifact").and_then(|a| a.as_str()).map(String::from);
                let ver = j.pointer("/version/artifactVersion").and_then(|a| a.as_str()).map(String::from);
                nested_paths.push((path.to_string(), artifact.map(|a| (a, ver))));
            }
        }
    }
}

/// Ajoute à `jm.nested` les jars imbriqués `nested_paths` (repli sur l'identifiant déclaré si le jar est illisible).
fn add_nested<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    jm: &mut JarMeta,
    nested_paths: Vec<(String, Option<Nested>)>,
    depth: u32,
    budget: &mut u32,
) {
    for (path, fallback) in nested_paths {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Some(bytes) = read_entry(zip, &path, MAX_NESTED_BYTES) else {
            if let Some((a, v)) = fallback {
                jm.nested.push((a, v));
            }
            continue;
        };
        let Ok(mut inner) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            if let Some((a, v)) = fallback {
                jm.nested.push((a, v));
            }
            continue;
        };
        let sub = scan(&mut inner, depth - 1, budget);
        if sub.mods.is_empty() {
            if let Some((a, v)) = fallback {
                jm.nested.push((a, v));
            }
        }
        for m in &sub.mods {
            jm.nested.push((m.id.clone(), m.version.clone()));
            for (p, pv) in &m.provides {
                jm.nested.push((p.clone(), pv.clone().or_else(|| m.version.clone())));
            }
        }
        jm.nested.extend(sub.nested);
    }
}
