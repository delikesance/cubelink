use super::*;
use std::time::Duration;
use std::time::Instant;

mod calm;
mod fallback;
mod launch;
mod panel;
mod switch;

/// Pilote de test : horloge simulee, journal des effets.
struct Sim {
    m: Machine,
    t0: Instant,
    now: Instant,
}

impl Sim {
    fn new() -> Sim {
        let t0 = Instant::now();
        Sim { m: Machine::new(), t0, now: t0 }
    }

    fn send(&mut self, ev: Event) -> Vec<Effect> {
        self.m.apply(ev, self.now)
    }

    /// Avance de `ms` millisecondes par battements de 16 ms ; rend tous les effets (hors cadence) et verifie au passage que
    /// le niveau des panneaux ne saute jamais.
    fn run(&mut self, ms: u64) -> Vec<Effect> {
        let end = self.now + Duration::from_millis(ms);
        let mut all = Vec::new();
        let mut last = self.m.levels(self.now).0;
        while self.now < end {
            self.now = (self.now + Duration::from_millis(16)).min(end);
            let before = self.m.levels(self.now).0;
            // pente maximale de `ease` : 3, soit 0,093 par battement de 16 ms sur CLOSE_MS
            assert!(
                (before - last).abs() < 0.1,
                "saut des panneaux entre deux battements : {last} -> {before} ({:?})",
                self.m.flow()
            );
            let fx = self.m.apply(Event::Tick, self.now);
            let after = self.m.levels(self.now).0;
            assert!(
                (after - before).abs() < 0.002,
                "saut des panneaux dans un battement : {before} -> {after} ({:?})",
                self.m.flow()
            );
            last = after;
            all.extend(fx.into_iter().filter(|e| !matches!(e, Effect::Timer(_))));
        }
        all
    }

    fn cover(&self) -> f32 {
        self.m.levels(self.now).0
    }

    fn card(&self) -> f32 {
        self.m.levels(self.now).1
    }

    fn at_ms(&self) -> u128 {
        self.now.duration_since(self.t0).as_millis()
    }
}

const REVEAL_MS: u64 = (OPEN_DELAY_MS + OPEN_MS) as u64 + 32;

/// Lancement complet depuis le launcher jusque dans le jeu.
fn launched() -> Sim {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(1500);
    s.send(Event::WindowShown);
    s.run(3000);
    s.send(Event::Reveal);
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::InGame);
    s
}
