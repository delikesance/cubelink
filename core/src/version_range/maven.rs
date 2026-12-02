//! Plages au format Maven (Forge, NeoForge) et familles de versions.

use super::*;
use std::cmp::Ordering;

/// Borne : version + « incluse ».
pub(super) type Bound = Option<(String, bool)>;

pub(super) struct Interval {
    pub(super) lo: Bound,
    pub(super) hi: Bound,
    pub(super) exact: Option<String>,
}

pub(super) fn maven_intervals(range: &str) -> Option<Vec<Interval>> {
    let r = range.trim();
    if !r.starts_with('[') && !r.starts_with('(') {
        if r.contains(',') || r.is_empty() {
            return None;
        }
        return Some(vec![Interval { lo: Some((r.to_string(), true)), hi: None, exact: None }]);
    }
    let mut out = Vec::new();
    let mut rest = r;
    loop {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
        if rest.is_empty() {
            break;
        }
        let open = rest.chars().next()?;
        if open != '[' && open != '(' {
            return None;
        }
        let end = rest.find([']', ')'])?;
        let close = rest[end..].chars().next()?;
        let inner = &rest[1..end];
        let (lo_inc, hi_inc) = (open == '[', close == ']');
        match inner.split_once(',') {
            Some((lo, hi)) => {
                let (lo, hi) = (lo.trim(), hi.trim());
                out.push(Interval {
                    lo: (!lo.is_empty()).then(|| (lo.to_string(), lo_inc)),
                    hi: (!hi.is_empty()).then(|| (hi.to_string(), hi_inc)),
                    exact: None,
                });
            }
            None => {
                if !(lo_inc && hi_inc) || inner.trim().is_empty() {
                    return None;
                }
                out.push(Interval { lo: None, hi: None, exact: Some(inner.trim().to_string()) });
            }
        }
        rest = &rest[end + 1..];
    }
    (!out.is_empty()).then_some(out)
}

pub(super) fn maven_matches(range: &str, v: &Ver) -> Option<bool> {
    let ivs = maven_intervals(range)?;
    let mut unknown = false;
    for iv in &ivs {
        match interval_has(iv, v) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    if unknown {
        None
    } else {
        Some(false)
    }
}

pub(super) fn interval_has(iv: &Interval, v: &Ver) -> Option<bool> {
    if let Some(e) = &iv.exact {
        return cmp_ver(v, &parse_version(e)?).map(|o| o == Ordering::Equal);
    }
    if let Some((lo, inc)) = &iv.lo {
        let o = cmp_ver(v, &parse_version(lo)?)?;
        if o == Ordering::Less || (o == Ordering::Equal && !inc) {
            return Some(false);
        }
    }
    if let Some((hi, inc)) = &iv.hi {
        let o = cmp_ver(v, &parse_version(hi)?)?;
        if o == Ordering::Greater || (o == Ordering::Equal && !inc) {
            return Some(false);
        }
    }
    Some(true)
}

/// `true` si une borne de la plage Maven partage `major.minor` avec `version` (ex. `[1.21,1.21.1)` pour `1.21.1`).
pub fn same_family(range: &str, version: &str) -> bool {
    let Some(Ver::Release { nums: vn, .. }) = parse_version(version) else { return false };
    let fam = |s: &str| match parse_version(s) {
        Some(Ver::Release { nums, .. }) => nums.len() >= 2 && vn.len() >= 2 && nums[0] == vn[0] && nums[1] == vn[1],
        _ => false,
    };
    maven_intervals(range).is_some_and(|ivs| {
        ivs.iter().any(|iv| {
            iv.exact.as_deref().is_some_and(fam)
                || iv.lo.as_ref().is_some_and(|(v, _)| fam(v))
                || iv.hi.as_ref().is_some_and(|(v, _)| fam(v))
        })
    })
}

// ---------- Texte lisible ----------
