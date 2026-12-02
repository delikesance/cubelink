//! Détection et déplacements de la fenêtre du jeu, plein écran.

use super::super::curtain_window;
use super::super::debug::dbg;
use super::super::game_window::{self, FRAME_BITS};
use super::super::util::{hw, rect_differs};
use super::super::{watch, Shared, WM_APP_RAISE};
use super::focus::unminimize;
use super::placement::to_screen;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Les fenetres adoptees sont POSSEDEES par celle du launcher.
pub(crate) unsafe fn is_attached(s: &Shared, hwnd: HWND) -> bool {
    let parent = hw(s.parent);
    !parent.is_null() && GetWindow(hwnd, GW_OWNER) == parent
}

/// Une fenetre du jeu vient d'etre creee : le rideau remonte juste au-dessus d'elle (sur son fil).
pub(crate) unsafe fn on_detected(s: &Shared, win: isize) {
    let c = s.curtain();
    if !c.is_null() {
        PostMessageW(c, WM_APP_RAISE, 0, win);
    }
}

/// Une fenetre du jeu bouge d'elle-meme (recentrage, plein ecran, agrandissement).
/// * LA fenetre du jeu, posee : recalage sur la zone, via le fil de l'interface.
/// * Une fenetre a nous (garee, adoptee) qui n'est PAS posee et que le jeu ramene VISIBLE sur un ecran : regaree tout de suite.
///   Une fenetre adoptee ne se voit que posee sur la zone, sous le rideau ; sans cela elle resterait a l'ecran, sans cadre, jusqu'a
///   sa pose.
///
/// Dans les deux cas la demande est asynchrone : elle prend effet quand le jeu pompe ses messages. Entre le moment ou il se
/// deplace lui-meme et celui ou il traite notre demande, sa fenetre est la ou IL l'a mise : ce delai-la est le sien.
pub(crate) unsafe fn on_moved(s: &Shared, hwnd: HWND) {
    let h = hwnd as isize;
    let (placed, ours, view) = {
        let mut st = s.lock();
        let placed = st.machine.flow().placed() && !st.pose_pending && st.current == Some(h);
        // Pas encore posee, et le jeu lui a remis son cadre (il change ses attributs de fenetre pendant son demarrage) : il est
        // retire tout de suite, la ou elle est garee, et la pose attendra le calme (`guard::pose_waits`).
        let reframed =
            !placed && st.adopted.contains(&h) && GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & FRAME_BITS != 0;
        if reframed {
            st.reframed_at = Some(std::time::Instant::now());
            let closing = st.close_asked;
            drop(st);
            if !closing {
                game_window::request_fix(s, h, s.parent, None);
            }
            st = s.lock();
        }
        (placed, st.origin.contains_key(&h), st.view)
    };
    if placed {
        note_fullscreen(s, hwnd, true);
        unminimize(s, hwnd);
        // Recalage DIRECT, d'ici (fil de surveillance : sans fenetre, donc vraiment asynchrone) : il n'attend ni le fil de
        // l'interface ni la file des appels synchrones, ou une correction de cadre peut occuper le jeu pendant deux allers-retours.
        // Une fenetre posee a qui le jeu remet cadre et taille (mesure : 8/31/8/8 px autour de la zone) revient ainsi sur la zone,
        // donc sous le rideau, au premier passage du jeu dans sa file ; le cadre est retire ensuite (`sync`).
        if let Some((x, y, w, hgt)) = to_screen(s, view) {
            if rect_differs(hwnd, x, y, w, hgt) {
                SetWindowPos(hwnd, null_mut(), x, y, w, hgt, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            }
        }
        curtain_window::request_sync(s);
    } else if ours && IsWindowVisible(hwnd) != 0 && !MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_null() {
        dbg(&format!("fenetre {h:#x} revenue a l'ecran avant sa pose : regaree"));
        watch::park_offscreen(hwnd);
    }
}

/// Plein ecran du jeu, quelle que soit la version de Minecraft (lectures locales, aucun message vers le jeu). Trois bibliotheques
/// de fenetrage selon la version : LWJGL2 (jusqu'a 1.12.2), GLFW (1.13 a 26.2), SDL3 (26.3 et plus). Ce qu'elles font TOUTES en
/// passant en plein ecran : retirer la barre de titre et donner elles-memes a la fenetre la taille de son ecran ; en sortant :
/// remettre leur style normal, AVEC barre de titre. D'ou :
/// * entree : pas de barre de titre ET (`moved`, la fenetre vient de bouger) taille = celle de l'ecran, alors que notre zone de
///   jeu est ailleurs. La TAILLE seule, pas le rectangle : SDL3 (mesure sur 26.3 Fabric) deplace en (0,0) puis redimensionne en
///   deux appels, et notre recalage passe entre les deux (on lit (138,167,1920x1080)). En renfort, `WS_EX_TOPMOST` (GLFW, mesure
///   sur 26.2 Fabric), qui ne depend pas de l'instant de lecture. Notre style a nous (`WS_POPUP` seul) ne l'a pas ;
/// * sortie : la barre de titre revient (GLFW et SDL3 mesures).
///
/// La regle du rectangle est suspendue `FULLSCREEN_SETTLE` apres chaque changement : c'est alors NOUS qui deplacons la fenetre
/// (zone agrandie a tout l'ecran, puis rendue), et un recalage en retard la poserait sur l'ecran entier sans demande du jeu.
/// Lu AVANT notre correction du cadre (`sync`). Annonce chaque changement a l'observateur (hors verrou).
pub(crate) unsafe fn note_fullscreen(s: &Shared, g: HWND, moved: bool) {
    // Nos propres recalages apres une bascule durent ~150 ms (mesure 26.3) ; un joueur qui rappuie sur F11 met ~0,8 s. A 1,5 s,
    // une entree rapide passait inapercue et il fallait trois appuis pour retrouver le plein ecran.
    const FULLSCREEN_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);
    let style = GetWindowLongPtrW(g, GWL_STYLE) as u32;
    let topmost = GetWindowLongPtrW(g, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
    let caption = style & WS_CAPTION == WS_CAPTION;
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(g, &mut r);
    let covers = monitor_sized(g, &r);
    if super::super::debug::dbg_on() {
        let ex = GetWindowLongPtrW(g, GWL_EXSTYLE) as u32;
        dbg(&format!(
            "plein ecran ? moved={moved} style={style:#010x} ex={ex:#010x} rect=({},{},{}x{}) ecran_entier={covers}",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        ));
    }
    let on = {
        let mut st = s.lock();
        if st.current != Some(g as isize) || st.close_asked {
            return;
        }
        let settled = st.fullscreen_at.is_none_or(|t| t.elapsed() >= FULLSCREEN_SETTLE);
        let elsewhere = to_screen(s, st.view)
            .is_none_or(|(x, y, w, h)| (r.left, r.top, r.right - r.left, r.bottom - r.top) != (x, y, w, h));
        let on = match st.fullscreen {
            false => !caption && (topmost || (moved && settled && covers && elsewhere)),
            true => !caption,
        };
        if on == st.fullscreen {
            return;
        }
        st.fullscreen = on;
        st.fullscreen_at = Some(std::time::Instant::now());
        st.refocus = true;
        on
    };
    let why = if topmost { "marque GLFW" } else { "fenetre a la taille de l'ecran" };
    s.log(if on {
        format!("plein ecran demande par le jeu ({why}) : le launcher passe en plein ecran")
    } else {
        "plein ecran quitte par le jeu".to_string()
    });
    s.emit(crate::HostEvent::Fullscreen(on));
}

/// Le rectangle ecran `r` de `g` a exactement la taille de son moniteur (position ignoree).
unsafe fn monitor_sized(g: HWND, r: &RECT) -> bool {
    let mon = MonitorFromWindow(g, MONITOR_DEFAULTTONULL);
    if mon.is_null() {
        return false;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(mon, &mut mi) != 0
        && (mi.rcMonitor.right - mi.rcMonitor.left, mi.rcMonitor.bottom - mi.rcMonitor.top)
            == (r.right - r.left, r.bottom - r.top)
}
