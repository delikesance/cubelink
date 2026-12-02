//! Contrôles de dépendances d'un mod : version de Minecraft, conflits, dépendances requises.

use super::*;

fn range_text(range: &str, flavor: Flavor) -> String {
    if vr::is_any(range) {
        String::new()
    } else {
        vr::describe(range, flavor)
    }
}

/// Dépendance `minecraft` d'un mod : version du jeu hors de la plage demandée ou exclue.
pub(super) fn check_minecraft_dep(
    out: &mut Vec<ModIssue>,
    file: &str,
    name: &str,
    dep: &crate::mod_meta::Dep,
    minecraft: &str,
    flavor: Flavor,
) {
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
            format!("Fait pour Minecraft {}, ce pack est en {minecraft}.", range_text(&dep.range, flavor))
        } else {
            format!("Incompatible avec Minecraft {minecraft}.")
        };
        push(out, file, name, "wrong_minecraft", "error", msg, None);
    }
}

/// Dépendance `breaks` / `incompatible` / `conflicts` : un autre jar présent tombe dans la plage visée.
pub(super) fn check_conflict(
    out: &mut Vec<ModIssue>,
    idx: &Index,
    file: &str,
    name: &str,
    dep: &crate::mod_meta::Dep,
    kind: DepKind,
    flavor: Flavor,
) {
    let id = dep.id.as_str();
    let (k, sev, text) = match kind {
        DepKind::Conflicts => ("incompatible", "warning", "Déconseillé avec"),
        _ => ("incompatible", "error", "Incompatible avec"),
    };
    for p in idx.get(id).into_iter().flatten().filter(|p| p.file != file) {
        let hit = if vr::is_any(&dep.range) {
            Some(true)
        } else {
            p.version.as_deref().and_then(|v| vr::matches(&dep.range, v, flavor))
        };
        if hit == Some(true) {
            push(out, file, name, k, sev, format!("{text} {}.", p.name), Some(p.file.clone()));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_required(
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
