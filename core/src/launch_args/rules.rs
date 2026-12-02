//! Normalisation des deux formats de version et évaluation des règles d'arguments.

use serde_json::Value;

use crate::mojang::libraries::{Arch, Os};
use crate::types::{Error, Result};

use super::LaunchVersion;

/// Vue normalisée des deux formats.
pub(super) struct Norm<'a> {
    pub(super) id: &'a str,
    pub(super) main_class: &'a str,
    pub(super) asset_id: &'a str,
    pub(super) libraries: &'a [Value],
    pub(super) jvm: Vec<Value>,
    pub(super) game: Vec<Value>,
    pub(super) legacy: Option<&'a str>,
}

pub(super) fn arr(v: &Option<Value>, key: &str) -> Vec<Value> {
    v.as_ref().and_then(|a| a.get(key)).and_then(Value::as_array).cloned().unwrap_or_default()
}

pub(super) fn normalize(v: &LaunchVersion) -> Result<Norm<'_>> {
    match v {
        LaunchVersion::Vanilla(j) => {
            if j.arguments.is_none() && j.minecraft_arguments.is_none() {
                return Err(Error::Invalid("JSON de version sans `arguments` ni `minecraftArguments`".into()));
            }
            let modern = j.arguments.is_some();
            Ok(Norm {
                id: &j.id,
                main_class: &j.main_class,
                asset_id: &j.asset_index.id,
                libraries: &j.libraries,
                jvm: arr(&j.arguments, "jvm"),
                game: arr(&j.arguments, "game"),
                legacy: if modern { None } else { j.minecraft_arguments.as_deref() },
            })
        }
        LaunchVersion::Merged(m) => {
            let legacy = m.game_args.is_empty() && m.jvm_args.is_empty();
            if legacy && m.minecraft_arguments.is_none() {
                return Err(Error::Invalid("profil fusionné sans arguments".into()));
            }
            Ok(Norm {
                id: &m.id,
                main_class: &m.main_class,
                asset_id: &m.asset_index.id,
                libraries: &m.libraries,
                jvm: m.jvm_args.clone(),
                game: m.game_args.clone(),
                legacy: if legacy { m.minecraft_arguments.as_deref() } else { None },
            })
        }
    }
}

pub(super) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(format!("arguments : {}", msg.into()))
}

pub(super) fn rule_applies(rule: &Value, os: Os, arch: Arch) -> bool {
    // Aucune fonctionnalité optionnelle (démo, résolution…) n'est active.
    if let Some(f) = rule.get("features").and_then(Value::as_object) {
        if f.values().any(|v| v.as_bool() != Some(false)) {
            return false;
        }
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
    true
}

pub(super) fn rules_allow(rules: &Value, os: Os, arch: Arch) -> Result<bool> {
    let rules = rules.as_array().ok_or_else(|| invalid("`rules` n'est pas un tableau"))?;
    if rules.is_empty() {
        return Ok(true);
    }
    let mut allowed = false;
    for r in rules {
        let value = match r.get("action").and_then(Value::as_str) {
            Some("allow") => true,
            Some("deny") => false,
            _ => return Err(invalid("règle sans action valide")),
        };
        if rule_applies(r, os, arch) {
            allowed = value;
        }
    }
    Ok(allowed)
}

/// Déplie les éléments (chaîne ou `{rules, value}`) en gabarits de chaînes non substituées.
pub(super) fn expand(items: &[Value], os: Os, arch: Arch) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) => out.push(s.clone()),
            Value::Object(o) => {
                if let Some(r) = o.get("rules") {
                    if !rules_allow(r, os, arch)? {
                        continue;
                    }
                }
                match o.get("value") {
                    Some(Value::String(s)) => out.push(s.clone()),
                    Some(Value::Array(a)) => {
                        for v in a {
                            out.push(v.as_str().ok_or_else(|| invalid("valeur non textuelle"))?.to_string());
                        }
                    }
                    _ => return Err(invalid("élément conditionnel sans `value`")),
                }
            }
            _ => return Err(invalid("élément d'argument inattendu")),
        }
    }
    Ok(out)
}
