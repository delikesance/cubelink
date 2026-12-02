//! Intervalles Fabric et description lisible d'une plage.

use super::*;

pub(super) fn fabric_intervals(range: &str) -> Option<Vec<Interval>> {
    let mut out = Vec::new();
    for alt in range.split("||") {
        let mut iv = Interval { lo: None, hi: None, exact: None };
        for t in alt.split_whitespace() {
            if is_wild(t) {
                continue;
            }
            let (op, rest) =
                ["<=", ">=", "<", ">", "="].iter().find_map(|p| t.strip_prefix(p).map(|r| (*p, r))).unwrap_or(("", t));
            if rest.is_empty() || rest.starts_with(['~', '^']) || rest.split('.').any(is_wild) {
                return None;
            }
            let s = rest.to_string();
            match op {
                ">=" => iv.lo = Some((s, true)),
                ">" => iv.lo = Some((s, false)),
                "<=" => iv.hi = Some((s, true)),
                "<" => iv.hi = Some((s, false)),
                _ => iv.exact = Some(s),
            }
        }
        out.push(iv);
    }
    (!out.is_empty()).then_some(out)
}

pub(super) fn fmt_interval(iv: &Interval) -> String {
    if let Some(e) = &iv.exact {
        return e.clone();
    }
    match (&iv.lo, &iv.hi) {
        (None, None) => "toute version".into(),
        (Some((v, true)), None) => format!("{v} ou plus récent"),
        (Some((v, false)), None) => format!("plus récent que {v}"),
        (None, Some((v, true))) => format!("{v} ou plus ancien"),
        (None, Some((v, false))) => format!("plus ancien que {v}"),
        (Some((a, ai)), Some((b, bi))) => {
            let a = if *ai { a.clone() } else { format!("{a} (exclu)") };
            let b = if *bi { b.clone() } else { format!("{b} (exclu)") };
            format!("entre {a} et {b}")
        }
    }
}

/// Plage en français court (« 1.0 ou plus récent », « entre 1.20.1 et 1.21 (exclu) »). Syntaxe inconnue : texte tel quel.
pub fn describe(range: &str, flavor: Flavor) -> String {
    let ivs = match flavor {
        Flavor::Fabric => fabric_intervals(range),
        Flavor::Maven => maven_intervals(range),
    };
    match ivs {
        Some(v) => v.iter().map(fmt_interval).collect::<Vec<_>>().join(" ou "),
        None => range.trim().to_string(),
    }
}
