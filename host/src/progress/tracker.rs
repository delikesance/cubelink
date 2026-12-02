//! Suivi du démarrage : état et transitions.

use super::phase::{Phase, Profile};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub struct Tracker {
    pub(super) start: Instant,
    pub(super) modded: bool,
    pub(super) mods_in_dir: u32,
    pub(super) phase: Phase,
    pub(super) starts: BTreeMap<Phase, Duration>,
    pub(super) counts: BTreeMap<Phase, u32>,
    pub(super) totals: BTreeMap<Phase, u32>,
    pub(super) prev: Option<Profile>,
    pub(super) last_line: Instant,
    pub(super) activity: Option<(String, Instant)>,
    pub(super) shown: f32,
    pub(super) ready_marker: bool,
    pub(super) window_seen: bool,
}

pub(super) fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)? + i;
    Some(&s[i..j])
}

impl Tracker {
    /// `mods_in_dir` : nombre de jars dans le dossier des mods (0 = jeu sans mods).
    pub fn new(mods_in_dir: u32, prev: Option<Profile>) -> Tracker {
        let now = Instant::now();
        Tracker {
            start: now,
            modded: mods_in_dir > 0,
            mods_in_dir,
            phase: Phase::Java,
            starts: BTreeMap::from([(Phase::Java, Duration::ZERO)]),
            counts: BTreeMap::new(),
            totals: BTreeMap::new(),
            prev,
            last_line: now,
            activity: None,
            shown: 0.0,
            ready_marker: false,
            window_seen: false,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub(super) fn advance(&mut self, to: Phase) {
        if to > self.phase {
            let t = self.start.elapsed();
            // les etapes sautees commencent (et finissent) maintenant
            for p in Phase::ALL {
                if p > self.phase && p <= to {
                    self.starts.entry(p).or_insert(t);
                }
            }
            self.phase = to;
        }
    }

    pub(super) fn bump(&mut self, p: Phase) {
        *self.counts.entry(p).or_insert(0) += 1;
    }

    /// Evenement hote : la fenetre du jeu est apparue (adoptee).
    pub fn window_shown(&mut self) {
        self.window_seen = true;
        self.advance(Phase::Window);
    }

    pub fn mark_ready(&mut self) {
        self.advance(Phase::Ready);
    }

    /// Comme `feed_line`, pour un bruit repete : la ligne est analysee mais ne compte pas comme de l'activite (la quietude de
    /// `looks_ready` ne repart pas de zero).
    pub fn feed_line_quiet(&mut self, line: &str) {
        let last = self.last_line;
        self.feed_line(line);
        self.last_line = last;
    }

    /// Temps ecoule depuis la derniere ligne utile.
    pub fn silent_for(&self) -> Duration {
        self.last_line.elapsed()
    }

    /// Profil a enregistrer apres un lancement reussi.
    pub fn finish_profile(&self) -> Profile {
        let total = self.start.elapsed().as_millis() as u64;
        Profile {
            total_ms: total,
            starts_ms: self.starts.iter().map(|(p, d)| (p.key().to_string(), d.as_millis() as u64)).collect(),
            counts: self.counts.iter().map(|(p, c)| (p.key().to_string(), *c)).collect(),
            runs: self.prev.as_ref().map_or(0, |p| p.runs) + 1,
        }
    }

    /// Heuristique de « pret » en l'absence de marqueur de l'agent : le jeu a fini ses textures et se tait depuis `quiet`.
    pub fn looks_ready(&self, quiet: Duration) -> bool {
        self.ready_marker || (self.phase >= Phase::Textures && self.window_seen && self.last_line.elapsed() >= quiet)
    }
}
