//! Synchronisation de la pose du jeu avec la vue du launcher.

use super::super::util::{self, clamp16, clamp_u16};
use super::super::Shared;
use super::fullscreen::set_fullscreen;
use super::window::{place, raise, to_screen};
use std::time::Instant;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

/// Cale le rideau (toujours) et le jeu (quand il est pose) sur la zone de jeu.
pub(crate) fn sync(s: &Shared) {
    let (view, placed, cur, pw, transient) = {
        let st = s.lock();
        // premiere pose en attente : la fenetre reste dans la scene cachee, rien ne la cale
        let placed = st.machine.flow().placed() && !st.pose_pending;
        let transient = st.current.is_some_and(|g| st.origin.get(&g).is_some_and(|o| o.transient));
        (st.view, placed, st.current, st.machine.panel_width(), transient)
    };
    let Some((x, y, w, h)) = to_screen(s, view) else { return };
    let moved = {
        let mut st = s.lock();
        let moved = st.curtain_rect != Some((x, y, w, h));
        st.curtain_rect = Some((x, y, w, h));
        moved
    };
    if moved {
        place(s, s.curtain, (x, y, w, h));
    }
    let Some(g) = cur.filter(|_| placed).filter(|g| util::exists(&s.conn, *g)) else { return };
    let inner = (w - pw).max(1);
    if transient {
        // Fenetre geree par le gestionnaire de fenetres (GNOME / XWayland) : on la redimensionne vraiment quand le panneau
        // s'ouvre. Un rognage XShape suffit a l'affichage mais XWayland ignore la zone d'entree rognee : la fenetre du jeu
        // garderait les clics au-dessus du panneau, visible mais inerte.
        let want = Some((g, x, y, inner, h));
        if std::mem::replace(&mut s.lock().game_rect, want) != want {
            place(s, g, (x, y, inner, h));
            let _ = s.conn.map_window(g);
        }
        return;
    }
    let (restage, remap, regame) = {
        let mut st = s.lock();
        let want = (view.0, view.1, inner, h);
        let restage = st.stage_rect != Some(want);
        st.stage_rect = Some(want);
        let remap = !std::mem::replace(&mut st.stage_mapped, true);
        let regame = st.game_rect != Some((g, 0, 0, w, h));
        st.game_rect = Some((g, 0, 0, w, h));
        (restage, remap, regame)
    };
    if restage {
        place(s, s.stage, (view.0, view.1, inner, h));
    }
    if remap {
        let _ = s.conn.map_window(s.stage);
        raise(s, s.stage);
    }
    if regame {
        // la fenetre du jeu garde la taille de la zone entiere, rognee par la scene quand le panneau est ouvert
        place(s, g, (0, 0, w, h));
    }
    // ICCCM 4.1.5 : la fenetre reparentee n'a plus de gestionnaire de fenetres, c'est a nous de lui dire ou elle est (absolu,
    // racine), y compris quand seule sa position absolue change (launcher deplace) : SDL / GLFW attendent ce message.
    if moved || restage || regame {
        notify_game(s, g, false);
    }
}

/// Envoie au jeu le `ConfigureNotify` SYNTHETIQUE de l'ICCCM 4.1.5 : sa geometrie reelle (taille du serveur) en coordonnees
/// ABSOLUES de la racine. `force` : meme si rien n'a change depuis le dernier envoi (le jeu vient de demander un deplacement ou un
/// redimensionnement et en attend la reponse). Sans effet pour le repli transitoire (le gestionnaire de fenetres s'en charge).
pub(crate) fn notify_game(s: &Shared, g: u32, force: bool) {
    let c = &s.conn;
    if s.lock().origin.get(&g).is_none_or(|o| o.transient) {
        return;
    }
    let Some((_, _, w, h)) = util::geometry(c, g) else { return };
    let Some((x, y)) = util::position_in(c, g, s.root) else { return };
    let rect = (x, y, w, h);
    {
        let mut st = s.lock();
        if !force && st.notified == Some((g, rect)) {
            return;
        }
        st.notified = Some((g, rect));
    }
    let ev = ConfigureNotifyEvent {
        response_type: CONFIGURE_NOTIFY_EVENT,
        sequence: 0,
        event: g,
        window: g,
        above_sibling: x11rb::NONE,
        x: clamp16(x),
        y: clamp16(y),
        width: clamp_u16(w),
        height: clamp_u16(h),
        border_width: 0,
        override_redirect: false,
    };
    let _ = c.send_event(false, g, EventMask::STRUCTURE_NOTIFY, ev);
    s.flush();
}

/// Proprietes que SDL / GLFW lisent chez un gestionnaire de fenetres : pas de cadre (`_NET_FRAME_EXTENTS` a 0), fenetre `Normal`.
pub(super) fn mark_managed(s: &Shared, win: u32) {
    let (c, a) = (&s.conn, &s.atoms);
    let _ = c.change_property32(PropMode::REPLACE, win, a._NET_FRAME_EXTENTS, AtomEnum::CARDINAL, &[0, 0, 0, 0]);
    let _ = c.change_property32(PropMode::REPLACE, win, a.WM_STATE, a.WM_STATE, &[1, 0]);
    // NormalState, pas d'icone
}

/// Le jeu a deplace ou redimensionne SA fenetre (`e` : sa geometrie dans la scene). Ce qui n'est pas notre calage est une
/// correction a refaire, et peut etre un plein ecran : fenetre de la taille de l'ecran alors que la zone n'est pas l'ecran.
pub(crate) fn game_moved(s: &Shared, win: u32, got: (i32, i32, i32, i32)) {
    let (zone, current, closing, fullscreen, placed, known, transient) = {
        let st = s.lock();
        (
            st.view,
            st.current == Some(win),
            st.close_asked,
            st.fullscreen,
            st.machine.flow().placed() && !st.pose_pending,
            st.origin.contains_key(&win) && st.adopted.contains(&win),
            st.origin.get(&win).is_some_and(|o| o.transient),
        )
    };
    if !known {
        return;
    }
    // notre propre calage : (0, 0) dans la scene ; en transitoire, le jeu est enfant de la racine et son ConfigureNotify est en
    // coordonnees ecran. Sans ce second cas, l'echo de notre recalage serait pris pour un mouvement du jeu (plein ecran quitte aussitot).
    let ours = if transient { to_screen(s, zone) } else { Some((0, 0, zone.2, zone.3)) };
    if ours == Some(got) {
        return;
    }
    if got.0 <= -30000 {
        return; // notre propre garage
    }
    if current && !closing {
        // le moniteur du launcher, pas le bureau virtuel : un jeu 1920 x 1080 sur le moniteur de 3840 x 1080 est en plein ecran
        let (_, _, mw, mh) = util::monitor_rect(&s.conn, s.root, s.parent);
        let covers = (got.2, got.3) == (mw, mh);
        let on = if fullscreen { covers || s.lock().fullscreen_msg } else { covers && (zone.2, zone.3) != (mw, mh) };
        if on != fullscreen {
            set_fullscreen(
                s,
                on,
                if on { "fenetre a la taille de l'ecran" } else { "fenetre plus a la taille de l'ecran" },
            );
        }
    }
    let note = {
        let mut st = s.lock();
        st.game_rect = None; // a recaler
        if !placed {
            st.reframed_at = Some(Instant::now());
        }
        // le jeu et l'hote se disputent la geometrie : un compte, journalise au plus toutes les 5 s
        st.fights += 1;
        let now = Instant::now();
        if st.fight_logged.is_none_or(|t| now.saturating_duration_since(t) >= std::time::Duration::from_secs(5)) {
            st.fight_logged = Some(now);
            Some(std::mem::take(&mut st.fights))
        } else {
            None
        }
    };
    if let Some(n) = note {
        s.log(format!("le jeu a deplace ou redimensionne sa fenetre {:#x} : {} x {} en ({}, {}) au lieu de {} x {} ; recalee ({n} correction(s))", win, got.2, got.3, got.0, got.1, zone.2, zone.3));
    }
    if !closing && placed {
        sync(s);
    }
    // le jeu attend la reponse a sa demande (SDL_SyncWindow) : geometrie definitive, meme si rien n'a bouge apres correction
    if !closing {
        notify_game(s, win, true);
    }
    s.flush();
}
