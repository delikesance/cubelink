use super::*;
use std::cmp::Ordering;
use Flavor::{Fabric, Maven};

fn m(r: &str, v: &str, f: Flavor) -> Option<bool> {
    matches(r, v, f)
}

#[test]
fn comparaison_de_versions() {
    assert_eq!(compare("1.21.1", "1.21"), Some(Ordering::Greater));
    assert_eq!(compare("1.21", "1.21.0"), Some(Ordering::Equal));
    assert_eq!(compare("1.9", "1.10"), Some(Ordering::Less));
    assert_eq!(compare("21.1.250", "21.1.9"), Some(Ordering::Greater));
    assert_eq!(compare("1.0.0-beta.2", "1.0.0"), Some(Ordering::Less));
    assert_eq!(compare("1.0.0-beta.2", "1.0.0-beta.10"), Some(Ordering::Less));
    assert_eq!(compare("1.0.0-alpha", "1.0.0-beta"), Some(Ordering::Less));
    assert_eq!(compare("1.0.0-rc1", "1.0.0-rc2"), Some(Ordering::Less));
    assert_eq!(compare("1.0.0+build.5", "1.0.0"), Some(Ordering::Equal));
    assert_eq!(compare("1.21-pre1", "1.21"), Some(Ordering::Less));
    assert_eq!(compare("1.21-pre1", "1.20.6"), Some(Ordering::Greater));
    assert_eq!(compare("24w14a", "24w13a"), Some(Ordering::Greater));
    assert_eq!(compare("24w14a", "1.21"), None);
    assert_eq!(compare("abc", "1.0"), None);
    assert_eq!(compare("${file.jarVersion}", "1.0"), None);
}

#[test]
fn fabric_operateurs() {
    assert_eq!(m(">=1.0", "1.0", Fabric), Some(true));
    assert_eq!(m(">=1.0", "0.9", Fabric), Some(false));
    assert_eq!(m(">1.0", "1.0", Fabric), Some(false));
    assert_eq!(m("<=1.0", "1.0", Fabric), Some(true));
    assert_eq!(m("<1.0", "1.0", Fabric), Some(false));
    assert_eq!(m("=1.2.3", "1.2.3", Fabric), Some(true));
    assert_eq!(m("1.2.3", "1.2.4", Fabric), Some(false));
    assert_eq!(m("*", "whatever", Fabric), Some(true));
    assert_eq!(m(">=1.20 <1.21", "1.20.4", Fabric), Some(true));
    assert_eq!(m(">=1.20 <1.21", "1.21", Fabric), Some(false));
}

#[test]
fn fabric_tilde_caret_wildcard_ou() {
    assert_eq!(m("~1.20.1", "1.20.4", Fabric), Some(true));
    assert_eq!(m("~1.20.1", "1.21", Fabric), Some(false));
    assert_eq!(m("~1.20.1", "1.20.0", Fabric), Some(false));
    assert_eq!(m("^1.2", "1.9.1", Fabric), Some(true));
    assert_eq!(m("^1.2", "2.0", Fabric), Some(false));
    assert_eq!(m("1.20.x", "1.20.6", Fabric), Some(true));
    assert_eq!(m("1.20.*", "1.21.1", Fabric), Some(false));
    assert_eq!(m("1.x", "1.5", Fabric), Some(true));
    assert_eq!(m("1.20.1 || 1.20.4", "1.20.4", Fabric), Some(true));
    assert_eq!(m("1.20.1 || 1.20.4", "1.20.2", Fabric), Some(false));
    assert_eq!(m(">=1.21- <1.22-", "1.21.1", Fabric), Some(true));
}

#[test]
fn fabric_indecidable() {
    assert_eq!(m(">=1.0", "24w14a", Fabric), None);
    assert_eq!(m(">=1.0", "n/a", Fabric), None);
    assert_eq!(m(">=truc", "1.0", Fabric), None);
    assert_eq!(m("1.20.1 || machin", "1.21", Fabric), None);
    assert_eq!(m("1.20.1 || machin", "1.20.1", Fabric), Some(true));
}

#[test]
fn maven_intervalles() {
    assert_eq!(m("[1.20.1,1.21)", "1.20.1", Maven), Some(true));
    assert_eq!(m("[1.20.1,1.21)", "1.21", Maven), Some(false));
    assert_eq!(m("[1.20.1,1.21)", "1.20.6", Maven), Some(true));
    assert_eq!(m("(,1.21]", "1.21", Maven), Some(true));
    assert_eq!(m("(,1.21]", "1.21.1", Maven), Some(false));
    assert_eq!(m("[1.0,)", "5.0", Maven), Some(true));
    assert_eq!(m("[1.0,)", "0.5", Maven), Some(false));
    assert_eq!(m("(1.0,)", "1.0", Maven), Some(false));
    assert_eq!(m("[1.20.1]", "1.20.1", Maven), Some(true));
    assert_eq!(m("[1.20.1]", "1.20.2", Maven), Some(false));
    assert_eq!(m("[1.0,2.0),[3.0,4.0)", "3.5", Maven), Some(true));
    assert_eq!(m("[1.0,2.0),[3.0,4.0)", "2.5", Maven), Some(false));
    assert_eq!(m("[21.1,)", "21.1.250", Maven), Some(true));
}

#[test]
fn maven_version_nue_et_indecidable() {
    assert_eq!(m("1.0", "1.5", Maven), Some(true));
    assert_eq!(m("1.0", "0.5", Maven), Some(false));
    assert_eq!(m("", "0.5", Maven), Some(true));
    assert_eq!(m("[1.0,machin)", "1.5", Maven), None);
    assert_eq!(m("[1.0,2.0", "1.5", Maven), None);
    assert_eq!(m("[1.0,)", "${x}", Maven), None);
    assert_eq!(m("[1.0,)", "24w14a", Maven), None);
}

#[test]
fn format_mc_prefixe_indecidable_et_famille() {
    assert_eq!(m("[26.1.2-12.5.5,)", "12.6.12", Maven), None);
    assert_eq!(m("[26.1.2-12.5.5,)", "26.1.2-12.6.1", Maven), Some(true));
    assert!(same_family("[1.21,1.21.1)", "1.21.1"));
    assert!(same_family("[1.20.1,1.21)", "1.21.4"));
    assert!(!same_family("[1.20,1.20.2)", "1.21.1"));
}

#[test]
fn texte_lisible() {
    assert_eq!(describe(">=1.0", Fabric), "1.0 ou plus récent");
    assert_eq!(describe("[1.0,)", Maven), "1.0 ou plus récent");
    assert_eq!(describe("1.0", Maven), "1.0 ou plus récent");
    assert_eq!(describe("[1.20.1,1.21)", Maven), "entre 1.20.1 et 1.21 (exclu)");
    assert_eq!(describe("[1.20.1]", Maven), "1.20.1");
    assert_eq!(describe("1.20.1", Fabric), "1.20.1");
    assert_eq!(describe(">=1.20 <1.21", Fabric), "entre 1.20 et 1.21 (exclu)");
    assert_eq!(describe("1.20.1 || 1.20.4", Fabric), "1.20.1 ou 1.20.4");
    assert_eq!(describe("~1.20.1", Fabric), "~1.20.1");
    assert_eq!(describe("<2", Fabric), "plus ancien que 2");
}
