//! Plein écran du jeu et du launcher.

use super::super::util;
use super::super::Shared;
use super::sync::sync;
use crate::health::HostEvent;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

/// Pose / retire `_NET_WM_STATE_FULLSCREEN` dans la propriete `_NET_WM_STATE` de `win` (les autres etats sont conserves) : GLFW et SDL
/// relisent cette propriete pour savoir s'ils sont en plein ecran.
pub(super) fn mark_net_fullscreen(s: &Shared, win: u32, on: bool) {
    let (c, a) = (&s.conn, &s.atoms);
    if !util::exists(c, win) {
        return;
    }
    let mut v = util::prop32(c, win, a._NET_WM_STATE, AtomEnum::ATOM, 64).unwrap_or_default();
    let had = v.contains(&a._NET_WM_STATE_FULLSCREEN);
    if on == had {
        return;
    }
    if on {
        v.push(a._NET_WM_STATE_FULLSCREEN);
    } else {
        v.retain(|x| *x != a._NET_WM_STATE_FULLSCREEN);
    }
    if v.is_empty() {
        let _ = c.delete_property(win, a._NET_WM_STATE);
    } else {
        let _ = c.change_property32(PropMode::REPLACE, win, a._NET_WM_STATE, AtomEnum::ATOM, &v);
    }
}

/// Demande (en client normal : message client `_NET_WM_STATE` a la racine) au gestionnaire de fenetres d'ajouter (1) ou de retirer
/// (0) le plein ecran de la fenetre du launcher.
fn ask_launcher_fullscreen(s: &Shared, on: bool) {
    let a = &s.atoms;
    let ev =
        ClientMessageEvent::new(32, s.parent, a._NET_WM_STATE, [u32::from(on), a._NET_WM_STATE_FULLSCREEN, 0, 1, 0]);
    let _ = s.conn.send_event(false, s.root, EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT, ev);
}

/// Le jeu entre dans / sort du plein ecran (message EWMH ou fenetre a la taille de l'ecran) : annonce `HostEvent::Fullscreen`, met la
/// fenetre du launcher en plein ecran (ou la rend), pose l'etat sur la fenetre du jeu, recale la zone. Sans effet si rien ne change.
pub(crate) fn set_fullscreen(s: &Shared, on: bool, why: &str) {
    // fenetre du launcher deja en plein ecran avant nous : on n'y touche pas, on ne la « rendra » donc pas
    let already = on
        && util::prop32(&s.conn, s.parent, s.atoms._NET_WM_STATE, AtomEnum::ATOM, 64)
            .is_some_and(|v| v.contains(&s.atoms._NET_WM_STATE_FULLSCREEN));
    let (changed, game, ask) = {
        let mut st = s.lock();
        let changed = st.fullscreen != on;
        st.fullscreen = on;
        let ask = if on { !st.launcher_fs && !already } else { st.launcher_fs };
        if ask {
            st.launcher_fs = on;
        }
        (changed, st.current, ask)
    };
    if let Some(g) = game {
        mark_net_fullscreen(s, g, on);
    }
    if ask {
        ask_launcher_fullscreen(s, on);
    }
    if changed {
        s.log(if on {
            format!("plein ecran demande par le jeu ({why}) : le launcher passe en plein ecran")
        } else {
            format!("plein ecran quitte par le jeu ({why}) : le launcher revient a son etat")
        });
        s.emit(HostEvent::Fullscreen(on));
    }
    s.lock().game_rect = None; // a recaler
    sync(s);
    s.flush();
}

/// `_NET_WM_STATE` visant la fenetre du jeu (GLFW / SDL l'envoient a la RACINE, le gestionnaire de fenetres ne gerant plus cette
/// fenetre reparentee) : `action` 0 retire, 1 ajoute, 2 bascule le plein ecran.
pub(crate) fn net_wm_state_request(s: &Shared, win: u32, action: u32) {
    let (current, closing, on) = {
        let st = s.lock();
        (st.current == Some(win) && st.adopted.contains(&win), st.close_asked || st.fell_back, st.fullscreen)
    };
    if !current || closing {
        return;
    }
    let want = match action {
        0 => false,
        1 => true,
        2 => !on,
        _ => return,
    };
    s.lock().fullscreen_msg = want;
    set_fullscreen(s, want, "message _NET_WM_STATE");
}

/// Fin du plein ecran (fin du jeu, repli, arret de l'hote) : le launcher revient a son etat d'avant ; `game` perd l'etat. Idempotent.
pub(crate) fn end_fullscreen(s: &Shared, game: Option<u32>) {
    let (was, ours) = {
        let mut st = s.lock();
        st.fullscreen_msg = false;
        (std::mem::take(&mut st.fullscreen), std::mem::take(&mut st.launcher_fs))
    };
    if let Some(g) = game {
        mark_net_fullscreen(s, g, false);
    }
    if ours && util::exists(&s.conn, s.parent) {
        ask_launcher_fullscreen(s, false);
    }
    if was || ours {
        s.log("fin du plein ecran : le launcher revient a son etat");
        s.flush();
    }
    if was {
        s.emit(HostEvent::Fullscreen(false));
    }
}
