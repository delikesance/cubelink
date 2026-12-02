//! Correction du style de la fenêtre du jeu.

use super::super::util::hw;
use super::super::{mark_shown, Shared};
use super::adoption::{announce, hide_from_taskbar, note_owner};
use super::origin::{Returned, FRAME_BITS, STRIP};
use super::region::animate_region;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Corrections de la fenetre du jeu (style etendu, proprietaire, cadre, decoupe) : elles peuvent bloquer tant que le jeu ne pompe
/// pas ses messages.
pub(super) unsafe fn fix_now(s: &Shared, g: HWND, parent: isize, region: Option<(i32, i32, i32)>) {
    if IsWindow(g) == 0 {
        return; // detruite (jeu ferme ou tue) : ses styles se lisent a zero, ce qui ressemblerait a un cadre a corriger
    }
    hide_from_taskbar(g);
    if GetWindow(g, GW_OWNER) as isize != parent {
        SetWindowLongPtrW(g, GWLP_HWNDPARENT, parent);
        // Aller-retour synchrone vers le jeu : quand il revient, le jeu a traite le changement. Le proprietaire relu plus bas est
        // donc celui qui tient vraiment, pas une valeur que le jeu s'apprete a defaire.
        SetWindowPos(
            g,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
    let style = GetWindowLongPtrW(g, GWL_STYLE) as u32;
    // `IsWindow` relu APRES le style : une fenetre detruite entre-temps rend un style nul, qui n'est pas un cadre remis
    if (style & FRAME_BITS != 0 || style & WS_POPUP == 0) && IsWindow(g) != 0 {
        SetWindowLongPtrW(g, GWL_STYLE, ((style & !STRIP) | WS_POPUP) as isize);
        SetWindowPos(
            g,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        if style & FRAME_BITS != 0 {
            log_style_fix(s);
        }
    }
    if let Some((w, h, pw)) = region {
        let (aw, ah, apw) = s.lock().region;
        // meme taille de zone : la bande s'ouvre ou se ferme en glissant ; zone redimensionnee : tout de suite (suivre la fenetre)
        let from = if (aw, ah) == (w, h) { apw } else { pw };
        animate_region(s, g, w, h, from, pw);
        s.lock().region = (w, h, pw);
    }
    if note_owner(s, g as isize) {
        // Rattachement obtenu apres coup. Une fenetre affichee pendant qu'elle n'etait pas possedee n'a pas ete reconnue comme LA
        // fenetre du jeu (l'evenement d'affichage l'a seulement garee) : c'est le moment.
        if IsWindowVisible(g) != 0 {
            let mut st = s.lock();
            if st.current.is_none() && st.adopted.contains(&(g as isize)) {
                mark_shown(&mut st, g as isize);
            }
        }
        announce(s, g as isize);
    }
}

/// Journal de la correction du cadre, au plus une ligne par seconde : un jeu qui insisterait ne doit pas noyer le journal. Le
/// libelle dit ce qui est constate (des bits de cadre sur une fenetre vivante), pas pourquoi : le jeu repose son style en quittant
/// le plein ecran (F11), mais aussi en changeant de taille ou d'attributs pendant son demarrage (mesure : NeoForge).
fn log_style_fix(s: &Shared) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if l.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *l = Some(Instant::now());
    }
    s.log("cadre de la fenetre remis par le jeu : retire a nouveau");
}

/// Zone de travail (gauche, haut, droite, bas) de l'ecran ou se trouve la fenetre du launcher (a defaut : l'ecran principal).
pub(super) unsafe fn work_area(parent: isize) -> (i32, i32, i32, i32) {
    let mon = MonitorFromWindow(hw(parent), MONITOR_DEFAULTTOPRIMARY);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    }
    (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom)
}

/// Style rendu a une fenetre. LA fenetre du jeu retrouve un cadre complet meme si son style d'origine n'en avait pas (jeu regle
/// en plein ecran) : une fenetre sans barre de titre ne peut pas etre deplacee par le joueur.
pub(super) fn returned_style(r: &Returned) -> u32 {
    let style = r.origin.style & !(WS_VISIBLE | WS_MINIMIZE | WS_MAXIMIZE);
    if r.main && style & WS_CAPTION != WS_CAPTION {
        (style & !WS_POPUP) | WS_OVERLAPPEDWINDOW
    } else {
        style
    }
}
