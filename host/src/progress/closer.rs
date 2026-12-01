//! Suivi de la fermeture du jeu.

use super::phase::Phase;
use super::snapshot::{Snapshot, StageView};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Etapes d'une FERMETURE propre : on demande au jeu de se fermer comme le ferait le joueur (croix de la fenetre) ; il quitte
/// le monde, arrete le serveur integre, enregistre, puis s'eteint. Jamais de coup de force : seul le jeu dit quand il a fini.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClosePhase {
    Ask,
    Quit,
    Save,
    Exit,
}

impl ClosePhase {
    const ALL: [ClosePhase; 4] = [ClosePhase::Ask, ClosePhase::Quit, ClosePhase::Save, ClosePhase::Exit];

    pub fn label(self) -> &'static str {
        match self {
            ClosePhase::Ask => "Demande de fermeture au jeu",
            ClosePhase::Quit => "Sortie du monde",
            ClosePhase::Save => "Enregistrement du monde",
            ClosePhase::Exit => "Arrêt de Java",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            ClosePhase::Ask => "Cubelink demande au jeu de se fermer…",
            ClosePhase::Quit => "Le jeu quitte le monde…",
            ClosePhase::Save => "Le monde s'enregistre, rien n'est coupé…",
            ClosePhase::Exit => "Java s'éteint proprement…",
        }
    }
}

pub struct Closer {
    start: Instant,
    phase: ClosePhase,
    starts: BTreeMap<ClosePhase, Duration>,
    last_line: Instant,
    exited: bool,
    shown: f32,
    activity: Option<(String, Instant)>,
}

impl Default for Closer {
    fn default() -> Self {
        Self::new()
    }
}

impl Closer {
    pub fn new() -> Closer {
        let now = Instant::now();
        Closer {
            start: now,
            phase: ClosePhase::Ask,
            starts: BTreeMap::from([(ClosePhase::Ask, Duration::ZERO)]),
            last_line: now,
            exited: false,
            shown: 0.0,
            activity: None,
        }
    }

    pub fn phase(&self) -> ClosePhase {
        self.phase
    }

    fn advance(&mut self, to: ClosePhase) {
        if to > self.phase {
            let t = self.start.elapsed();
            for p in ClosePhase::ALL {
                if p > self.phase && p <= to {
                    self.starts.entry(p).or_insert(t);
                }
            }
            self.phase = to;
        }
    }

    pub fn feed_line(&mut self, line: &str) {
        self.last_line = Instant::now();
        let l = line.trim_end();
        if l.contains("All chunks are saved") || l.contains("All dimensions are saved") {
            self.advance(ClosePhase::Exit); // l'enregistrement est fini : il ne reste que l'arret de Java
        } else if l.contains("Saving worlds")
            || l.contains("Saving chunks")
            || l.contains("Saving players")
            || l.contains("Saving level")
        {
            self.advance(ClosePhase::Save);
            self.activity = Some((l.split("]: ").last().unwrap_or(l).chars().take(80).collect(), Instant::now()));
        } else if l.contains("Stopping server")
            || l.contains("Stopping singleplayer server")
            || l.contains("Disconnecting")
            || l.contains("Server stopped")
            || l.contains("Stopping worker threads")
            || l.contains("Stopping!")
        {
            self.advance(ClosePhase::Quit);
            self.activity = Some((l.split("]: ").last().unwrap_or(l).chars().take(80).collect(), Instant::now()));
        }
    }

    pub fn mark_exited(&mut self) {
        self.exited = true;
        self.advance(ClosePhase::Exit);
    }

    pub fn snapshot(&mut self) -> Snapshot {
        let now = Instant::now();
        let elapsed = now.duration_since(self.start);
        let idx = ClosePhase::ALL.iter().position(|p| *p == self.phase).unwrap_or(0);
        let el = elapsed.as_secs_f32();
        // les etapes n'ont pas de duree connue : l'avancement suit les etapes REELLES, avec un mouvement doux au sein de chacune
        let within =
            0.9 * (1.0 - (-0.5 * (el - self.starts.get(&self.phase).map_or(0.0, |d| d.as_secs_f32())).max(0.0)).exp());
        let target = if self.exited { 1.0 } else { ((idx as f32 + within) / ClosePhase::ALL.len() as f32).min(0.97) };
        if target > self.shown {
            self.shown += (target - self.shown) * 0.15 + 0.0005;
        }
        let stages = ClosePhase::ALL
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let done = self.exited || i < idx;
                let took = if done {
                    let a = self.starts.get(p).copied();
                    let b = ClosePhase::ALL.get(i + 1).and_then(|n| self.starts.get(n)).copied().or(Some(elapsed));
                    match (a, b) {
                        (Some(a), Some(b)) if b > a => Some(b - a),
                        _ => None,
                    }
                } else {
                    None
                };
                StageView {
                    phase: Phase::Ready,
                    label: p.label().to_string(),
                    done,
                    current: !self.exited && i == idx,
                    took,
                    counter: None,
                }
            })
            .collect();
        Snapshot {
            phase: Phase::Ready,
            doing: if self.exited { "Jeu fermé proprement".to_string() } else { self.phase.doing().to_string() },
            closing: true,
            stages,
            fraction: self.shown.min(1.0),
            elapsed,
            remaining: None,
            overdue: false,
            first_run: false,
            activity: self
                .activity
                .as_ref()
                .filter(|(_, t)| now.duration_since(*t) < Duration::from_secs(8))
                .map(|(a, _)| a.clone()),
            silent_for: now.duration_since(self.last_line),
            detail: None,
        }
    }
}
