//! Analyse et comparaison des versions.

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Tok {
    N(u64),
    S(String),
}

impl Ord for Tok {
    fn cmp(&self, o: &Self) -> Ordering {
        match (self, o) {
            (Tok::N(a), Tok::N(b)) => a.cmp(b),
            (Tok::N(_), Tok::S(_)) => Ordering::Less,
            (Tok::S(_), Tok::N(_)) => Ordering::Greater,
            (Tok::S(a), Tok::S(b)) => a.cmp(b),
        }
    }
}
impl PartialOrd for Tok {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ver {
    /// `1.21.1`, `21.1.250`, `1.0-beta.2` : `pre` = `None` pour une version finale (la plus grande).
    Release { nums: Vec<u64>, pre: Option<Vec<Tok>> },
    /// `24w14a`.
    Snapshot(u64, u64, char),
}

pub(super) fn pre_tokens(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    for part in s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|p| !p.is_empty()) {
        let mut cur = String::new();
        let mut digit = false;
        for c in part.chars() {
            let d = c.is_ascii_digit();
            if !cur.is_empty() && d != digit {
                out.push(mk_tok(&cur, digit));
                cur.clear();
            }
            digit = d;
            cur.push(c.to_ascii_lowercase());
        }
        if !cur.is_empty() {
            out.push(mk_tok(&cur, digit));
        }
    }
    out
}

pub(super) fn mk_tok(s: &str, digit: bool) -> Tok {
    if digit {
        s.parse().map(Tok::N).unwrap_or_else(|_| Tok::S(s.to_string()))
    } else {
        Tok::S(s.to_string())
    }
}

pub(super) fn parse_snapshot(s: &str) -> Option<Ver> {
    let b = s.as_bytes();
    if b.len() == 6
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b'w'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5].is_ascii_lowercase()
    {
        let y = s[0..2].parse().ok()?;
        let w = s[3..5].parse().ok()?;
        return Some(Ver::Snapshot(y, w, b[5] as char));
    }
    None
}

pub(super) fn parse_version(s: &str) -> Option<Ver> {
    let s = s.trim();
    let s = s.split('+').next().unwrap_or("");
    if s.is_empty() || s.contains("${") {
        return None;
    }
    if let Some(v) = parse_snapshot(s) {
        return Some(v);
    }
    let (main, pre) = match s.split_once('-') {
        Some((m, p)) => (m, Some(pre_tokens(p))),
        None => (s, None),
    };
    let nums: Option<Vec<u64>> = main.split('.').map(|p| p.parse().ok()).collect();
    let nums = nums?;
    if nums.is_empty() {
        return None;
    }
    Some(Ver::Release { nums, pre })
}

pub(super) fn cmp_ver(a: &Ver, b: &Ver) -> Option<Ordering> {
    match (a, b) {
        (Ver::Snapshot(a1, a2, a3), Ver::Snapshot(b1, b2, b3)) => Some((a1, a2, a3).cmp(&(b1, b2, b3))),
        (Ver::Release { nums: an, pre: ap }, Ver::Release { nums: bn, pre: bp }) => {
            // `26.1.2-12.5.5` (version de Minecraft en préfixe) contre `12.6.12` : formats incomparables.
            let numeric_pre = |p: &Option<Vec<Tok>>| matches!(p, Some(t) if matches!(t.first(), Some(Tok::N(_))));
            if numeric_pre(ap) != numeric_pre(bp) {
                return None;
            }
            let n = an.len().max(bn.len());
            for i in 0..n {
                let o = an.get(i).copied().unwrap_or(0).cmp(&bn.get(i).copied().unwrap_or(0));
                if o != Ordering::Equal {
                    return Some(o);
                }
            }
            Some(match (ap, bp) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(x), Some(y)) => x.cmp(y),
            })
        }
        _ => None,
    }
}
