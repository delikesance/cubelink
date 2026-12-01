//! Adoption d'une fenêtre de jeu : cadre retiré, propriétaire, barre des tâches.

use super::super::embedded::{self, Adoption};
use super::super::util::{class_name, hw};
use super::super::{mark_shown, Refused, Shared};
use super::origin::{FRAME_BITS, STRIP};
use crate::health::HostEvent;
use std::ptr::null_mut;
use std::time::Instant;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Retire le cadre de `g` s'il en a un (ou s'il n'est pas `WS_POPUP`), sans la deplacer. Vrai si des bits de cadre etaient presents.
/// Synchrone vers le jeu.
pub(super) unsafe fn strip_frame(g: HWND) -> bool {
    let style = GetWindowLongPtrW(g, GWL_STYLE) as u32;
    if (style & FRAME_BITS == 0 && style & WS_POPUP != 0) || IsWindow(g) == 0 {
        return false;
    }
    SetWindowLongPtrW(g, GWL_STYLE, ((style & !STRIP) | WS_POPUP) as isize);
    SetWindowPos(g, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    style & FRAME_BITS != 0
}

pub(super) fn adopt_now(s: &Shared, win: isize) {
    unsafe {
        let t = Instant::now();
        if embedded::adopt(s, win) == Adoption::Gone {
            return;
        }
        let ms = t.elapsed().as_millis();
        let owned = note_owner(s, win);
        s.log(format!(
            "fenetre {} adoptee en {ms} ms{}",
            class_name(hw(win)),
            if owned { "" } else { " (proprietaire refuse)" }
        ));
        // deja visible (adoption tardive) : equivalent d'un affichage
        if IsWindowVisible(hw(win)) != 0 {
            let mut st = s.lock();
            if st.current.is_none() && st.origin.contains_key(&win) {
                mark_shown(&mut st, win);
            }
        }
        announce(s, win);
    }
}

/// Releve, apres une tentative TERMINEE, si `win` est bien possedee par la fenetre du launcher, et tient le compte des refus pour
/// la garde (`crate::guard`). Vrai si elle l'est (ou n'existe plus : rien a reprocher).
pub(super) fn note_owner(s: &Shared, win: isize) -> bool {
    let (owned, owner) = unsafe {
        let owner = GetWindow(hw(win), GW_OWNER) as isize;
        (IsWindow(hw(win)) == 0 || owner == s.parent, owner)
    };
    enum Note {
        Nothing,
        /// Premier refus d'une fenetre qui peut etre LA fenetre du jeu.
        Refused,
        /// Premier refus d'une AUTRE fenetre alors que LA fenetre du jeu est tenue : sans consequence.
        Shrugged,
    }
    let note = {
        let mut st = s.lock();
        if !st.origin.contains_key(&win) {
            return owned; // rendue entre-temps
        }
        if owned {
            st.refused.remove(&win);
            Note::Nothing
        } else if st.current.is_some_and(|c| c != win) {
            // LA fenetre du jeu est connue et ce n'est pas celle-ci : le refus d'une fenetre secondaire ne dit rien de la Scene
            // (le joueur voit et joue son jeu). Ni compte, ni nouvelle tentative, ni repli : une ligne de journal.
            st.refused.remove(&win);
            if st.shrugged.insert(win) {
                Note::Shrugged
            } else {
                Note::Nothing
            }
        } else if let Some(r) = st.refused.get_mut(&win) {
            r.attempts += 1;
            Note::Nothing
        } else {
            let now = Instant::now();
            st.refused.insert(win, Refused { since: now, attempts: 1, asked: now });
            Note::Refused
        }
    };
    match note {
        Note::Refused => s.log(format!(
            "rattachement refuse : proprietaire de la fenetre = {owner:#x} (attendu {:#x}), nouvelles tentatives",
            s.parent
        )),
        Note::Shrugged => s.log(format!(
            "fenetre secondaire ({}) non rattachee : sans consequence, la fenetre du jeu est dans la Scene",
            unsafe { class_name(hw(win)) }
        )),
        Note::Nothing => {}
    }
    owned
}

/// Annonce `HostEvent::Adopted` (une fois par lancement) : `win` est LA fenetre du jeu, affichee et possedee par le launcher.
pub(crate) fn announce(s: &Shared, win: isize) {
    let class = unsafe {
        if IsWindow(hw(win)) == 0 || GetWindow(hw(win), GW_OWNER) as isize != s.parent {
            return;
        }
        class_name(hw(win))
    };
    let after_ms = {
        let mut st = s.lock();
        if st.announced || st.current != Some(win) {
            return;
        }
        st.announced = true;
        st.started.map_or(0, |t| t.elapsed().as_millis() as u64)
    };
    s.log(format!("fenetre du jeu ({class}) rattachee a la Scene, {after_ms} ms apres le lancement"));
    s.emit(HostEvent::Adopted { class, after_ms });
}

/// Aucune icone de barre des taches / Alt+Tab pour une fenetre du jeu : outil (pas de bouton), jamais « fenetre d'application ».
/// Le style etendu n'est lu par le shell que quand la fenetre (re)devient visible : on la cache le temps du changement si besoin.
pub(crate) unsafe fn hide_from_taskbar(win: HWND) {
    let ex = GetWindowLongPtrW(win, GWL_EXSTYLE) as u32;
    let want = (ex & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW;
    if want == ex {
        return;
    }
    let visible = IsWindowVisible(win) != 0;
    if visible {
        ShowWindow(win, SW_HIDE);
    }
    SetWindowLongPtrW(win, GWL_EXSTYLE, want as isize);
    SetWindowPos(
        win,
        null_mut(),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    );
    if visible {
        ShowWindow(win, SW_SHOWNA);
    }
}
