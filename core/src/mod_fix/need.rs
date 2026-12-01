//! Ce qu'un problème exige d'un jar, et si un jar le satisfait.

use super::*;

/// Besoins d'un remplacement : chaque id doit être fourni par le jar, avec une version dans toutes les plages.
#[derive(Clone, Default)]
pub(super) struct Need {
    pub(super) reqs: Vec<(String, Vec<String>, Flavor)>,
    /// Le candidat doit accepter ces dépendances telles qu'installées : `Some(v)` = sa plage doit contenir `v`,
    /// `None` = il ne doit pas l'exiger du tout.
    pub(super) accept: Vec<(String, Option<String>)>,
    /// Jar que le candidat remplacerait (pour la simulation dans le pack).
    pub(super) replace: Option<String>,
}

impl Need {
    pub(super) fn reqs(reqs: Vec<(String, Vec<String>, Flavor)>) -> Self {
        Need { reqs, ..Default::default() }
    }
    pub(super) fn tries(&self) -> usize {
        if self.accept.is_empty() {
            MAX_TRIES
        } else {
            MAX_REALIGN_TRIES
        }
    }
}

pub(super) fn version_ok(ranges: &[String], flavor: Flavor, version: Option<&str>) -> bool {
    match version {
        // Version inconnue : indécidable, on ne bloque pas.
        None => true,
        Some(v) => ranges.iter().all(|r| vr::matches(r, v, flavor) != Some(false)),
    }
}

/// Versions sous lesquelles `meta` fournit `id` (mod, `provides`, jars imbriqués).
pub(super) fn provided_versions(meta: &JarMeta, loader: &str, id: &str) -> Vec<Option<String>> {
    let mut out = Vec::new();
    for m in mod_check::selected(meta, loader) {
        if m.id == id {
            out.push(m.version.clone());
        }
        for (p, pv) in &m.provides {
            if p == id {
                out.push(pv.clone().or_else(|| m.version.clone()));
            }
        }
    }
    for (n, v) in &meta.nested {
        if n == id {
            out.push(v.clone());
        }
    }
    out
}

pub(super) fn meta_satisfies(meta: &JarMeta, loader: &str, need: &Need) -> bool {
    need.reqs.iter().all(|(id, ranges, flavor)| {
        provided_versions(meta, loader, id).iter().any(|v| version_ok(ranges, *flavor, v.as_deref()))
    }) && meta_accepts(meta, loader, &need.accept)
}

/// Les dépendances obligatoires déclarées par le jar acceptent les versions données (`None` : ne pas l'exiger).
pub(super) fn meta_accepts(meta: &JarMeta, loader: &str, accept: &[(String, Option<String>)]) -> bool {
    accept.iter().all(|(id, have)| {
        mod_check::selected(meta, loader).iter().all(|m| {
            m.deps.iter().filter(|d| d.kind == DepKind::Required && d.id == *id).all(|d| match have {
                None => false,
                Some(v) => version_ok(std::slice::from_ref(&d.range), m.flavor(), Some(v)),
            })
        })
    })
}

/// Le jar vise bien ce Minecraft et ce loader.
pub(super) fn compat_ok(meta: &Arc<JarMeta>, mc: &str, loader: &str) -> bool {
    let (issues, _) = mod_check::analyze(&[("candidat.jar".to_string(), meta.clone())], mc, loader);
    !issues.iter().any(|i| i.kind == "wrong_minecraft" || i.kind == "wrong_loader")
}
