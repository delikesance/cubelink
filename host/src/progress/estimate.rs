//! Estimation de l'avancement et vue instantanée.

use super::phase::Phase;
use super::snapshot::{Snapshot, StageView};
use super::tracker::Tracker;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

impl Tracker {
    fn default_starts(&self) -> BTreeMap<Phase, f32> {
        // secondes depuis le lancement ; a defaut d'historique, un profil « plausible » selon la taille du modpack
        let k = if self.modded { 1.0 + (self.mods_in_dir as f32 / 40.0).min(6.0) } else { 1.0 };
        let mut t = 0.0;
        let mut m = BTreeMap::new();
        for p in Phase::ALL {
            m.insert(p, t);
            t += match p {
                Phase::Java => 1.8,
                Phase::Scan => 1.0 * k,
                Phase::Mixin => 2.0 * k,
                Phase::Bootstrap => 2.0 * k,
                Phase::ModLoad => 3.0 * k,
                Phase::Window => 1.2,
                Phase::Resources => 2.5 * k,
                Phase::Textures => 2.5 * k,
                Phase::World => 3.0,
                Phase::Ready => 0.0,
            };
        }
        m
    }

    fn predicted_starts(&self) -> BTreeMap<Phase, f32> {
        let mut out = self.default_starts();
        if let Some(p) = &self.prev {
            if p.total_ms > 0 {
                // l'historique remplace les valeurs par defaut ; les etapes inconnues du profil sont interpolees
                let mut last = 0.0;
                for ph in Phase::ALL {
                    if let Some(ms) = p.starts_ms.get(ph.key()) {
                        last = *ms as f32 / 1000.0;
                    }
                    out.insert(ph, last);
                }
                out.insert(Phase::Ready, p.total_ms as f32 / 1000.0);
            }
        }
        out
    }

    fn shown_phases(&self) -> Vec<Phase> {
        Phase::ALL
            .into_iter()
            .filter(|p| (self.modded || !p.modded_only()) && (*p != Phase::World || self.phase >= Phase::World))
            .collect()
    }

    /// Image de l'etat courant (appelee ~30 fois / s).
    pub fn snapshot(&mut self) -> Snapshot {
        let now = Instant::now();
        let elapsed = now.duration_since(self.start);
        let ps = self.predicted_starts();
        let phases = self.shown_phases();
        let first_run = self.prev.as_ref().is_none_or(|p| p.total_ms == 0);
        let total = ps[&Phase::Ready].max(1.0);
        // debut / fin predits de l'etape courante (en sautant les etapes masquees)
        let cur = if phases.contains(&self.phase) {
            self.phase
        } else {
            *phases.iter().rev().find(|p| **p <= self.phase).unwrap_or(&Phase::Java)
        };
        let idx = phases.iter().position(|p| *p == cur).unwrap_or(0);
        let next = phases.get(idx + 1).copied().unwrap_or(Phase::Ready);
        let s0 = ps[&cur];
        let s1 = ps[&next].max(s0 + 0.5);
        let in_phase = elapsed.as_secs_f32() - self.starts.get(&cur).map_or(0.0, |d| d.as_secs_f32());
        let counter_frac = self.counter_fraction(cur);
        let time_frac = in_phase / (s1 - s0);
        // dans l'etape : le compteur reel prime ; sinon le temps, avec une asymptote a 92 % (jamais d'« arrivee » avant la vraie)
        let within = match counter_frac {
            Some(f) => f.clamp(0.0, 0.97),
            None => 0.92 * (1.0 - (-2.2 * time_frac.max(0.0)).exp()),
        };
        let overdue = counter_frac.is_none() && time_frac > 1.6 && cur != Phase::Ready;
        let target = if cur == Phase::Ready { 1.0 } else { ((s0 + within * (s1 - s0)) / total).clamp(0.0, 0.985) };
        // monotone + lissage (n'avance jamais a reculons, ne saute pas)
        self.shown = if target > self.shown { self.shown + (target - self.shown) * 0.12 + 0.0005 } else { self.shown };
        if cur == Phase::Ready {
            self.shown = 1.0;
        }
        let fraction = self.shown.min(1.0);
        let remaining = if first_run || cur == Phase::Ready {
            None
        } else {
            let rem = (total - (s0 + within * (s1 - s0))).max(0.0);
            Some(Duration::from_secs_f32(rem))
        };
        let stages = phases
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let done = i < idx || cur == Phase::Ready;
                let took = if done {
                    let a = self.starts.get(p).copied();
                    let b = phases.get(i + 1).and_then(|n| self.starts.get(n)).copied().or(Some(elapsed));
                    match (a, b) {
                        (Some(a), Some(b)) if b > a => Some(b - a),
                        _ => None,
                    }
                } else {
                    None
                };
                StageView {
                    phase: *p,
                    label: p.label().to_string(),
                    done,
                    current: *p == cur && cur != Phase::Ready,
                    took,
                    counter: self.counter_text(*p),
                }
            })
            .collect();
        let activity = self
            .activity
            .as_ref()
            .filter(|(_, t)| now.duration_since(*t) < Duration::from_secs(6))
            .map(|(a, _)| a.clone());
        Snapshot {
            phase: cur,
            doing: cur.doing().to_string(),
            closing: false,
            stages,
            fraction,
            elapsed,
            remaining,
            overdue,
            first_run,
            activity,
            silent_for: now.duration_since(self.last_line),
            detail: self.counter_text(cur),
        }
    }

    fn expected(&self, p: Phase) -> Option<u32> {
        self.totals.get(&p).copied().or_else(|| self.prev.as_ref().and_then(|pr| pr.counts.get(p.key()).copied())).or(
            match p {
                Phase::Scan if self.mods_in_dir > 0 => Some(self.mods_in_dir),
                _ => None,
            },
        )
    }

    fn counter_fraction(&self, p: Phase) -> Option<f32> {
        let c = *self.counts.get(&p)? as f32;
        let e = self.expected(p)? as f32;
        if e > 0.0 {
            Some(c / e)
        } else {
            None
        }
    }

    fn counter_text(&self, p: Phase) -> Option<String> {
        let c = *self.counts.get(&p)?;
        Some(match (p, self.expected(p)) {
            (Phase::Scan, Some(e)) => format!("{} / {}", c.min(e.max(c)), e.max(c)),
            (Phase::Textures, _) => format!("{c} atlas"),
            (Phase::World, _) => format!("Zone de départ : {c} %"),
            (Phase::Scan, None) => format!("{c} mods"),
            (_, Some(e)) if e >= c => format!("{c} / {e}"),
            _ => return None,
        })
    }
}
