//! Ce que la Scène demande à l'hôte (fenêtre native du jeu), et l'essai « fenêtre jamais affichée ».

use std::path::Path;
use std::sync::OnceLock;

use super::health::{READY_MAX, READY_QUIET};

/// Ce que la Scene demande a l'hote. `cubelink_host::GameHost` en production ; un faux hote dans les tests, pour prouver
/// sans fenetre que chaque chemin rend le rideau.
pub(crate) trait HostApi: Send + Sync {
    fn relayout(&self, x: i32, y: i32, w: i32, h: i32);
    fn begin(&self, title: &str, mods_dir: &Path, profile_path: &Path);
    fn watch(&self, pid: u32);
    fn feed_line(&self, line: &str);
    fn is_ready(&self) -> bool;
    fn mark_ready(&self, profile_path: &Path);
    fn reveal(&self);
    fn begin_close(&self, title: &str);
    fn request_close(&self);
    fn cancel_close(&self);
    fn run_finished(&self);
    fn set_view(&self, game: bool);
    /// (un jeu est rattache, la zone du jeu est celle qu'on voit)
    fn view(&self) -> (bool, bool);
    fn panel(&self) -> bool;
    fn set_panel(&self, open: bool, width_px: i32) -> bool;
    fn set_calm(&self, calm: bool);
    /// Echelle d'affichage de la fenetre du launcher (rendu du rideau).
    fn set_scale(&self, scale: f32);
    /// Le jeu de ce lancement est cree avec la consigne « premiere fenetre cachee » : c'est a l'hote de l'afficher a la pose.
    fn expect_hidden(&self, hidden: bool);
}

#[cfg(any(windows, target_os = "linux"))]
impl HostApi for cubelink_host::GameHost {
    fn relayout(&self, x: i32, y: i32, w: i32, h: i32) {
        self.relayout(x, y, w, h)
    }
    fn begin(&self, title: &str, mods_dir: &Path, profile_path: &Path) {
        self.begin(title, "Lancement", Some(mods_dir), Some(profile_path))
    }
    fn watch(&self, pid: u32) {
        self.watch(pid)
    }
    fn feed_line(&self, line: &str) {
        self.feed_line(line)
    }
    fn is_ready(&self) -> bool {
        self.is_ready(READY_QUIET, READY_MAX)
    }
    fn mark_ready(&self, profile_path: &Path) {
        self.mark_ready(Some(profile_path))
    }
    fn reveal(&self) {
        self.reveal()
    }
    fn begin_close(&self, title: &str) {
        self.begin_close(title)
    }
    fn request_close(&self) {
        self.request_close()
    }
    fn cancel_close(&self) {
        self.cancel_close()
    }
    fn run_finished(&self) {
        self.run_finished()
    }
    fn set_view(&self, game: bool) {
        self.set_view(game)
    }
    fn view(&self) -> (bool, bool) {
        self.view()
    }
    fn panel(&self) -> bool {
        self.panel()
    }
    fn set_panel(&self, open: bool, width_px: i32) -> bool {
        self.set_panel(open, width_px)
    }
    fn set_calm(&self, calm: bool) {
        self.set_calm(calm)
    }
    fn set_scale(&self, scale: f32) {
        self.set_scale(scale)
    }
    fn expect_hidden(&self, hidden: bool) {
        self.expect_hidden(hidden)
    }
}

/// Essai « fenetre jamais affichee par le jeu » : `CUBELINK_STAGE_HIDE_START=1`, lue une fois. Sans elle rien ne change.
pub fn hide_start_switch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("CUBELINK_STAGE_HIDE_START").is_ok_and(|v| v.trim() == "1"))
}

/// Pur : le processus du jeu peut-il etre cree avec sa premiere fenetre cachee ? Seulement si l'essai est demande ET que ce
/// lancement est dans la Scene, ou l'hote affichera lui-meme la fenetre : partout ailleurs ce serait un jeu invisible.
pub fn hide_first_window(switch: bool, staged: bool) -> bool {
    switch && staged
}
