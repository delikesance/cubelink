//! Pose du jeu sur la zone et synchronisation.

use super::super::debug::dbg;
use super::super::game_window::{self, FRAME_BITS};
use super::super::util::{hw, rect_differs};
use super::super::Shared;
use super::focus::{refocus, unminimize};
use super::moves::note_fullscreen;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Zone de jeu `view` (coordonnees client du launcher) en coordonnees ecran ; `None` si le launcher est reduit ou la zone vide.
pub(super) unsafe fn to_screen(s: &Shared, view: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let parent = hw(s.parent);
    if IsIconic(parent) != 0 {
        return None;
    }
    let (x, y, w, h) = view;
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut pt = POINT { x, y };
    ClientToScreen(parent, &mut pt);
    Some((pt.x, pt.y, w, h))
}

/// Cale le rideau (toujours) et le jeu (quand il est pose) sur la zone de jeu ; maintient le jeu SOUS le rideau.
pub(crate) unsafe fn sync(s: &Shared) {
    let (view, placed, cur, pw, applied, closing) = {
        let st = s.lock();
        // premiere pose en attente : la fenetre est garee hors ecran, rien ne la cale sur la zone
        (
            st.view,
            st.machine.flow().placed() && !st.pose_pending,
            st.current,
            st.machine.panel_width(),
            st.region,
            st.close_asked,
        )
    };
    let Some((x, y, w, h)) = to_screen(s, view) else { return };
    let curtain = s.curtain();
    if rect_differs(curtain, x, y, w, h) {
        SetWindowPos(curtain, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    // une fenetre detruite (jeu ferme ou tue, avant que le launcher ne l'apprenne) n'est ni calee ni corrigee
    if let (true, Some(g)) = (placed, cur.filter(|g| IsWindow(hw(*g)) != 0)) {
        let g = hw(g);
        note_fullscreen(s, g, false);
        unminimize(s, g);
        refocus(s, g);
        // Le calage part AVANT la correction, et sur le fil de la fenetre du jeu (voir `game_window::show`) : il est asynchrone, le
        // jeu le traite a son prochain passage dans sa file. La correction du cadre, elle, lui coute deux allers-retours synchrones.
        // Quand le jeu repose son cadre ET une taille plus grande que la zone (mesure : NeoForge au demarrage, ~185 ms), sa fenetre
        // revient ainsi d'abord sous le rideau, puis perd son cadre, au lieu de deborder de la zone pendant toute la correction.
        let rect = rect_differs(g, x, y, w, h).then_some((x, y, w, h));
        let below = (IsWindowVisible(curtain) != 0 && GetWindow(curtain, GW_HWNDNEXT) != g).then_some(curtain as isize);
        if rect.is_some() || below.is_some() {
            game_window::place(s, g as isize, rect, below);
        }
        // Detection (lectures locales, sans message vers le jeu). Les CORRECTIONS (style, proprietaire, decoupe) sont synchrones
        // vers le fil du jeu, qui ne pompe plus ses messages pendant le chargement : elles partent sur le fil de la fenetre du jeu,
        // jamais sur celui de l'interface (sinon le launcher « ne repond plus »).
        let ex = GetWindowLongPtrW(g, GWL_EXSTYLE) as u32;
        let style = GetWindowLongPtrW(g, GWL_STYLE) as u32;
        // la decoupe peut disparaitre sans nous (fenetre recreee par le jeu) : on la verifie, pas seulement la valeur memorisee
        let lost = applied == (w, h, pw) && {
            let probe = CreateRectRgn(0, 0, 0, 0);
            let kind = GetWindowRgn(g, probe);
            DeleteObject(probe as _);
            kind == 0 // ERROR : plus de region
        };
        // une region TOUJOURS posee (pleine sans panneau, voir `game_window::apply_region`)
        let need_region = lost || applied != (w, h, pw);
        let need_ex = ((ex & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW) != ex; // le jeu peut reposer ses styles (plein ecran)
        let need_owner = GetWindow(g, GW_OWNER) as isize != s.parent; // adoption incomplete (fil du jeu occupe)
        let need_style = style & FRAME_BITS != 0 || style & WS_POPUP == 0; // F11 : le jeu rend son cadre
                                                                           // jamais apres une demande de fermeture : la fenetre se defait, ses styles ne sont plus a corriger
        if !closing && (need_ex || need_owner || need_style || need_region) {
            game_window::request_fix(s, g as isize, s.parent, need_region.then_some((w, h, pw)));
        }
    }
}

/// Affiche la fenetre du jeu sur la zone de jeu (sous le rideau) et lui donne le premier plan si le launcher l'a.
///
/// La PREMIERE pose attend que la fenetre soit calme (`guard::pose_waits`) : d'ici la elle reste garee hors ecran, et
/// `settle_pose` la pose a un battement suivant.
pub(crate) unsafe fn show_game(s: &Shared, g: HWND) {
    pose(s, g, false);
}

/// Pose en attente : la faire si son heure est venue (a chaque battement), ou tout de suite (`force`). Fil de l'interface.
pub(crate) unsafe fn settle_pose(s: &Shared, force: bool) {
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
    pose(s, hw(g), force);
}

pub(super) unsafe fn pose(s: &Shared, g: HWND, force: bool) {
    let framed = GetWindowLongPtrW(g, GWL_STYLE) as u32 & FRAME_BITS != 0;
    let (view, waits, was_pending) = {
        let mut st = s.lock();
        let now = std::time::Instant::now();
        let since = |t: Option<std::time::Instant>| t.map(|t| now.saturating_duration_since(t));
        let waits = !force && crate::guard::pose_waits(since(st.shown_at), since(st.reframed_at), framed);
        let was_pending = std::mem::replace(&mut st.pose_pending, waits);
        (st.view, waits, was_pending)
    };
    if waits {
        if !was_pending {
            dbg("premiere pose : attente du calme de la fenetre (garee hors ecran)");
        }
        if framed {
            game_window::request_fix(s, g as isize, s.parent, None);
        }
        return;
    }
    s.log("fenetre du jeu posee sur la zone de jeu");
    let Some((x, y, w, h)) = to_screen(s, view) else { return };
    game_window::show(s, g as isize, s.curtain() as isize, (x, y, w, h));
    if GetForegroundWindow() == hw(s.parent) {
        game_window::foreground(s, g as isize);
    }
}

/// Cache la fenetre du jeu (retour au launcher) et rend le premier plan au launcher.
pub(crate) unsafe fn hide_game(s: &Shared, g: HWND) {
    s.lock().pose_pending = false;
    game_window::hide(s, g as isize);
    if GetForegroundWindow() == g {
        game_window::foreground(s, s.parent);
    }
}
