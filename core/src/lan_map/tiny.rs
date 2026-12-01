//! Lecture des mappings Tiny (intermédiaire) et descripteurs de types.

use super::*;
use crate::types::{Error, Result};
use std::collections::HashMap;

/// Tiny (v1 ou v2) restreint à ce qu'il faut : classes et membres, espace `official` -> `intermediary`.
#[derive(Default)]
pub(super) struct Tiny {
    classes: HashMap<String, String>,
    /// (classe officielle, nom officiel, descripteur officiel) -> nom intermediary (méthodes et champs).
    pub(super) members: HashMap<(String, String, String), String>,
}

pub(super) fn parse_tiny(text: &str) -> Result<Tiny> {
    let mut lines = text.lines();
    let head = lines.next().unwrap_or("");
    let v2 = head.starts_with("tiny\t2");
    if !v2 && !head.starts_with("v1\t") {
        return Err(Error::Invalid("mappings intermediary : format tiny inconnu".into()));
    }
    let mut t = Tiny::default();
    let mut owner = String::new();
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        if v2 {
            match f.as_slice() {
                ["c", off, inter, ..] => {
                    t.classes.insert(off.to_string(), inter.to_string());
                    owner = off.to_string();
                }
                ["", "m" | "f", desc, off, inter, ..] => {
                    t.members.insert((owner.clone(), off.to_string(), desc.to_string()), inter.to_string());
                }
                _ => {}
            }
        } else {
            match f.as_slice() {
                ["CLASS", off, inter] => {
                    t.classes.insert(off.to_string(), inter.to_string());
                }
                ["METHOD" | "FIELD", cls, desc, off, inter] => {
                    t.members.insert((cls.to_string(), off.to_string(), desc.to_string()), inter.to_string());
                }
                _ => {}
            }
        }
    }
    if t.classes.is_empty() {
        return Err(Error::Invalid("mappings intermediary vides".into()));
    }
    Ok(t)
}

pub(super) fn primitive_desc(t: &str) -> Option<&'static str> {
    Some(match t {
        "void" => "V",
        "boolean" => "Z",
        "byte" => "B",
        "char" => "C",
        "short" => "S",
        "int" => "I",
        "long" => "J",
        "float" => "F",
        "double" => "D",
        _ => return None,
    })
}

/// Descripteur JVM d'un type ProGuard, en noms officiels (obfusqués).
pub(super) fn type_desc(t: &str, p: &Proguard) -> String {
    if let Some(base) = t.strip_suffix("[]") {
        return format!("[{}", type_desc(base, p));
    }
    if let Some(d) = primitive_desc(t) {
        return d.to_string();
    }
    let name = p.obf_of.get(t).map(String::as_str).unwrap_or(t);
    format!("L{};", name.replace('.', "/"))
}

/// Nom d'exécution (forme `Class.getName()`) d'un type, `-` pour un tableau.
pub(super) fn runtime_type(t: &str, p: &Proguard, tiny: Option<&Tiny>) -> String {
    if t.ends_with("[]") {
        return "-".into();
    }
    if primitive_desc(t).is_some() {
        return t.to_string();
    }
    let obf = p.obf_of.get(t).cloned().unwrap_or_else(|| t.to_string());
    match tiny.and_then(|x| x.classes.get(&obf.replace('.', "/"))) {
        Some(inter) => inter.replace('/', "."),
        None => obf,
    }
}
