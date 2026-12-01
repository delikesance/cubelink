//! Pagination des listes d'opérations et de versions.

use crate::hearth::model::SignedOp;
use crate::hearth::version::SignedVersion;

use super::{MAX_PAGE_ITEMS, PAGE_BUDGET};

/// Coupe une liste d'opérations (demandée avec une de plus que la page) à la taille d'une page.
pub(super) fn page_ops(mut ops: Vec<SignedOp>) -> (Vec<SignedOp>, bool) {
    let mut more = ops.len() > MAX_PAGE_ITEMS;
    ops.truncate(MAX_PAGE_ITEMS);
    let mut used = 0usize;
    let mut keep = 0usize;
    for op in &ops {
        used += serde_json::to_vec(op).map_or(usize::MAX / 2, |b| b.len() + 1);
        if used > PAGE_BUDGET && keep > 0 {
            break;
        }
        keep += 1;
    }
    if keep < ops.len() {
        ops.truncate(keep);
        more = true;
    }
    (ops, more)
}

/// Idem pour les versions, en ne coupant qu'entre deux numéros (les fourches d'un même numéro restent ensemble)
/// tant que c'est possible.
pub(super) fn page_versions(mut versions: Vec<SignedVersion>) -> (Vec<SignedVersion>, bool) {
    let mut more = versions.len() > MAX_PAGE_ITEMS;
    versions.truncate(MAX_PAGE_ITEMS);
    let mut used = 0usize;
    let mut keep = 0usize;
    for v in &versions {
        used += serde_json::to_vec(v).map_or(usize::MAX / 2, |b| b.len() + 1);
        if used > PAGE_BUDGET && keep > 0 {
            break;
        }
        keep += 1;
    }
    if keep < versions.len() || more {
        if keep < versions.len() {
            // Recule jusqu'à la frontière d'un numéro, sauf si un seul numéro remplit la page.
            let n = versions[keep - 1].header.number;
            let mut cut = keep;
            while cut > 0 && versions[cut - 1].header.number == n {
                cut -= 1;
            }
            if cut > 0 && versions.get(keep).is_some_and(|v| v.header.number == n) {
                keep = cut;
            }
            versions.truncate(keep);
        } else if let Some(last) = versions.last().map(|v| v.header.number) {
            // Page pleine par le nombre d'éléments : ne coupe pas une fourche en deux.
            let cut = versions.iter().rposition(|v| v.header.number != last).map_or(0, |i| i + 1);
            if cut > 0 {
                versions.truncate(cut);
            }
        }
        more = true;
    }
    (versions, more)
}
