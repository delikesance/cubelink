//! Avant-plan, pose et masquage du jeu.

use super::super::util;
use super::super::{dbg, Shared};
use super::curtain::launcher_has_focus;
use super::sync::sync;
use super::window::place;
use crate::guard;
use std::time::Instant;
use x11rb::protocol::xproto::*;

/// Donne le focus clavier a la fenetre du jeu (elle doit etre visible : une fenetre cachee refuserait).
///
/// Jamais quand le launcher n'est pas la fenetre active : le focus que le gestionnaire de fenetres a donne ailleurs n'est pas vole.
pub(crate) fn foreground(s: &Shared, g: u32) {
    if util::is_viewable(&s.conn, g) && launcher_has_focus(s) {
        let _ = s.conn.set_input_focus(InputFocus::PARENT, g, x11rb::CURRENT_TIME);
        s.flush();
    }
}

/// Affiche la fenetre du jeu sur la zone de jeu (sous le rideau) et lui donne le focus si le launcher l'a.
///
/// La PREMIERE pose attend que la fenetre soit calme (`guard::pose_waits`) : d'ici la elle reste dans la scene cachee, et
/// `settle_pose` la pose a un battement suivant.
pub(crate) fn show_game(s: &Shared, g: u32) {
    pose(s, g, false);
}

/// Pose en attente : la faire si son heure est venue (a chaque battement), ou tout de suite (`force`).
pub(crate) fn settle_pose(s: &Shared, force: bool) {
    let g = {
        let mut st = s.lock();
        if !st.pose_pending {
            return;
        }
        match st.current.filter(|_| st.machine.flow().placed()) {
            Some(g) => g,
            None => {
                st.pose_pending = false; // retour au launcher, jeu rendu ou termine entre-temps
                return;
            }
        }
    };
    pose(s, g, force);
}

fn pose(s: &Shared, g: u32, force: bool) {
    let (waits, was_pending, hidden) = {
        let mut st = s.lock();
        let now = Instant::now();
        let since = |t: Option<Instant>| t.map(|t| now.saturating_duration_since(t));
        let waits = !force && guard::pose_waits(since(st.shown_at), since(st.reframed_at), false);
        let was_pending = std::mem::replace(&mut st.pose_pending, waits);
        (waits, was_pending, st.expect_hidden)
    };
    if waits {
        if !was_pending {
            dbg("premiere pose : attente du calme de la fenetre (cachee dans la scene)");
        }
        return;
    }
    s.log("fenetre du jeu posee sur la zone de jeu");
    if hidden && !util::is_mapped(&s.conn, g) {
        s.log(format!("lancement cache : fenetre du jeu ({}) affichee par l'hote", util::class_name(&s.conn, g)));
        let _ = s.conn.map_window(g);
    }
    sync(s);
    s.flush();
    if launcher_has_focus(s) {
        foreground(s, g);
    }
}

/// Le jeu n'est plus rattache (fin du jeu, depart) : la scene vide ne doit pas rester affichee par-dessus le launcher.
pub(crate) fn unstage(s: &Shared) {
    {
        let mut st = s.lock();
        st.stage_mapped = false;
        st.stage_rect = None;
        st.game_rect = None;
    }
    let _ = s.conn.unmap_window(s.stage);
    s.flush();
}

/// Le launcher reprend le focus (Alt+Tab, clic sur la barre de titre) : le jeu le reprend s'il est dans le jeu, panneau ferme.
pub(crate) fn refocus(s: &Shared) {
    let g = {
        let st = s.lock();
        if !st.machine.in_game() || st.machine.panel_width() > 0 || st.pose_pending {
            return;
        }
        st.current
    };
    if let Some(g) = g {
        foreground(s, g);
    }
}

/// Retire la scene (retour au launcher) et rend le focus au launcher si le jeu l'avait.
pub(crate) fn hide_game(s: &Shared, g: u32) {
    let parked = {
        let mut st = s.lock();
        st.pose_pending = false;
        st.stage_mapped = false;
        st.game_rect = None;
        st.origin.get(&g).is_some_and(|o| o.transient)
    };
    if parked {
        place(s, g, (-32000, -32000, 10, 10));
    }
    let _ = s.conn.unmap_window(s.stage);
    let had_focus = s.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.focus == g);
    if had_focus {
        let _ = s.conn.set_input_focus(InputFocus::PARENT, s.parent, x11rb::CURRENT_TIME);
    }
    s.flush();
}
