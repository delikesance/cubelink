//! Plages au format Fabric.

use super::*;
use std::cmp::Ordering;

pub(super) fn fabric_matches(range: &str, v: &Ver) -> Option<bool> {
    let mut unknown = false;
    for alt in range.split("||") {
        match fabric_and(alt, v) {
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

pub(super) fn fabric_and(alt: &str, v: &Ver) -> Option<bool> {
    let mut res = Some(true);
    for t in alt.split_whitespace() {
        match fabric_cmp(t, v) {
            Some(false) => return Some(false),
            None => res = None,
            Some(true) => {}
        }
    }
    res
}

pub(super) fn is_wild(seg: &str) -> bool {
    matches!(seg, "x" | "X" | "*")
}

pub(super) fn release_nums(v: &Ver) -> Option<&Vec<u64>> {
    match v {
        Ver::Release { nums, .. } => Some(nums),
        Ver::Snapshot(..) => None,
    }
}

pub(super) fn fabric_cmp(tok: &str, v: &Ver) -> Option<bool> {
    if is_wild(tok) {
        return Some(true);
    }
    let (op, rest) = ["<=", ">=", "<", ">", "=", "~", "^"]
        .iter()
        .find_map(|p| tok.strip_prefix(p).map(|r| (*p, r)))
        .unwrap_or(("", tok));
    let segs: Vec<&str> = rest.split('.').collect();
    if segs.iter().any(|s| is_wild(s)) {
        let keep: Vec<&str> = segs.iter().take_while(|s| !is_wild(s)).copied().collect();
        let nums: Option<Vec<u64>> = keep.iter().map(|s| s.parse().ok()).collect();
        let nums = nums?;
        return match op {
            "" | "=" => {
                let vn = release_nums(v)?;
                Some(nums.iter().enumerate().all(|(i, n)| vn.get(i).copied().unwrap_or(0) == *n))
            }
            ">=" | "<" => {
                let lo = Ver::Release { nums, pre: None };
                let o = cmp_ver(v, &lo)?;
                Some(if op == ">=" { o != Ordering::Less } else { o == Ordering::Less })
            }
            _ => None,
        };
    }
    let b = parse_version(rest)?;
    match op {
        "" | "=" => cmp_ver(v, &b).map(|o| o == Ordering::Equal),
        ">=" => cmp_ver(v, &b).map(|o| o != Ordering::Less),
        ">" => cmp_ver(v, &b).map(|o| o == Ordering::Greater),
        "<=" => cmp_ver(v, &b).map(|o| o != Ordering::Greater),
        "<" => cmp_ver(v, &b).map(|o| o == Ordering::Less),
        "~" | "^" => {
            let Ver::Release { nums, .. } = &b else { return None };
            let hi = if op == "^" || nums.len() < 2 { vec![nums[0] + 1] } else { vec![nums[0], nums[1] + 1] };
            let hi = Ver::Release { nums: hi, pre: Some(vec![]) };
            let lo_ok = cmp_ver(v, &b)? != Ordering::Less;
            let hi_ok = cmp_ver(v, &hi)? == Ordering::Less;
            Some(lo_ok && hi_ok)
        }
        _ => None,
    }
}

// ---------- Maven ----------
