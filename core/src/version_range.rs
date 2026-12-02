//! Plages de versions des dépendances de mods : syntaxe Fabric / Quilt (`>=1.0 <2`, `~1.20.1`, `1.20.x`, `a || b`)
//! et syntaxe Maven de Forge / NeoForge (`[1.20.1,1.21)`, `[1.0,)`, `[1.20.1]`, version nue = « au moins »).
//!
//! `matches` renvoie `None` quand c'est indécidable (version ou plage illisible) : l'appelant ne signale alors rien.

use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Fabric,
    Maven,
}

/// Compare deux versions ; `None` si l'une est illisible ou si on mélange snapshot et version finale.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    cmp_ver(&parse_version(a)?, &parse_version(b)?)
}

/// Plage vide ou `*` : toute version convient.
pub fn is_any(range: &str) -> bool {
    let r = range.trim();
    r.is_empty() || r == "*"
}

/// `Some(true)` si `version` est dans `range`, `Some(false)` si elle n'y est pas, `None` si on ne peut pas savoir.
pub fn matches(range: &str, version: &str, flavor: Flavor) -> Option<bool> {
    if is_any(range) {
        return Some(true);
    }
    let v = parse_version(version)?;
    match flavor {
        Flavor::Fabric => fabric_matches(range, &v),
        Flavor::Maven => maven_matches(range, &v),
    }
}

// ---------- Fabric ----------

mod describe;
mod fabric;
mod maven;
mod parse;

pub use describe::*;
use fabric::*;
pub use maven::*;
use parse::*;

#[cfg(test)]
mod tests;
