//! Lecture des lignes du journal du jeu.

use super::phase::Phase;
use super::tracker::between;
use super::tracker::Tracker;
use std::time::Instant;

impl Tracker {
    /// Analyse une ligne de la sortie du jeu.
    pub fn feed_line(&mut self, line: &str) {
        self.last_line = Instant::now();
        let l = line.trim_end();
        if l.contains("[Cubelink] READY") {
            self.ready_marker = true;
            self.advance(Phase::Ready);
            return;
        }
        // --- mods : recherche
        if l.contains("Found mod file") || l.contains("Found library file") || l.contains("Found gamelibrary file") {
            self.advance(Phase::Scan);
            if l.contains("Found mod file") {
                self.bump(Phase::Scan);
            }
            if let Some(n) = between(l, "Found mod file \"", "\"").or_else(|| between(l, "Found library file \"", "\""))
            {
                self.activity = Some((n.to_string(), Instant::now()));
            }
            return;
        }
        if let Some(rest) = l.split("]: Loading ").nth(1) {
            // Fabric / Quilt : « Loading 147 mods: »
            if let Some(n) = rest.split_whitespace().next().and_then(|x| x.parse::<u32>().ok()) {
                if rest.contains("mods") {
                    self.advance(Phase::Scan);
                    self.totals.insert(Phase::Scan, n);
                    self.counts.insert(Phase::Scan, n);
                    return;
                }
            }
        }
        if l.contains("Vanilla bootstrap took")
            || l.contains("Setting user:")
            || l.contains("[minecraft/Bootstrap]")
            || l.contains("Loading Minecraft ")
        {
            self.advance(Phase::Bootstrap);
            return;
        }
        let low = l.to_ascii_lowercase();
        if low.contains("mixin") {
            if self.phase < Phase::Bootstrap {
                self.advance(Phase::Mixin);
                if let Some(n) = between(l, "Reference map '", "'") {
                    self.activity = Some((n.to_string(), Instant::now()));
                    self.bump(Phase::Mixin);
                }
            }
            return;
        }
        if l.contains("[modloading-") {
            self.advance(Phase::ModLoad);
            if let Some(name) = between(l, "/INFO] [", "/]") {
                self.activity = Some((name.to_string(), Instant::now()));
            }
            self.bump(Phase::ModLoad);
            return;
        }
        if l.contains("Backend library:") || l.contains("Using SDL") {
            self.advance(Phase::Window);
            return;
        }
        if l.contains("Reloading ResourceManager") {
            self.advance(Phase::Resources);
            return;
        }
        if l.contains("joined the game") {
            // le joueur est dans le monde : le jeu est pret
            self.advance(Phase::World);
            self.ready_marker = true;
            self.advance(Phase::Ready);
            return;
        }
        if l.contains("Preparing spawn area")
            || l.contains("Starting integrated server")
            || l.contains("chunks for player spawn")
            || l.contains("Preparing level")
        {
            self.advance(Phase::World);
            if let Some(p) = between(l, "area: ", "%").and_then(|x| x.trim().parse::<u32>().ok()) {
                self.counts.insert(Phase::World, p);
                self.totals.insert(Phase::World, 100);
            }
            return;
        }
        if l.contains("TextureAtlas")
            || (l.contains("Created:") && l.contains("atlas"))
            || l.contains("Sound engine started")
            || l.contains("OpenAL initialized")
        {
            self.advance(Phase::Textures);
            if l.contains("Created:") {
                self.bump(Phase::Textures);
                if let Some(n) = l.split_whitespace().last() {
                    self.activity =
                        Some((n.trim_end_matches("-atlas").trim_end_matches(".png").to_string(), Instant::now()));
                }
            }
            return;
        }
        if self.phase >= Phase::ModLoad && l.contains("Registering") {
            self.bump(Phase::ModLoad);
        }
    }
}
