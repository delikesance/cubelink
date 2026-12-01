//! Adoption de la fenêtre du jeu.

use super::super::debug::dbg;
use super::super::game_window::{self, STRIP};
use super::super::util::hw;
use super::super::Shared;
use std::ptr::null_mut;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Issue d'une adoption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Adoption {
    /// La fenetre n'existe deja plus (fenetre d'essai) ou a ete rendue entre-temps : rien n'est retenu.
    Gone,
    /// Les appels sont revenus. Le proprietaire reste a verifier (`game_window::note_owner`) : le jeu peut l'avoir refuse.
    Done,
}

/// Adoption : fenetre de premier niveau sans cadre, possedee par le launcher ; elle reste hors ecran jusqu'a ce que le rideau soit
/// ferme. Sur le fil de la fenetre du jeu (appels synchrones vers le jeu).
pub(crate) unsafe fn adopt(s: &Shared, h: isize) -> Adoption {
    let win = hw(h);
    let style = GetWindowLongPtrW(win, GWL_STYLE) as u32;
    // Cet appel attend le fil du jeu : mesure, plus de 20 s quand il charge ses mods. Le style lu juste avant peut donc etre
    // perime quand il s'applique. Le cas qui compte : le jeu a AFFICHE sa fenetre entre-temps ; lui reecrire un style sans
    // `WS_VISIBLE` la laisse « invisible » pour Windows, plus aucun affichage ne viendra, et elle ne serait jamais reconnue comme
    // LA fenetre du jeu (rideau ferme jusqu'au delai de garde). On le constate (ancien style rendu par l'appel, ou evenement
    // d'affichage vu par la surveillance) et on la reaffiche plus bas, une fois garee.
    let old = SetWindowLongPtrW(win, GWL_STYLE, ((style & !STRIP) | WS_POPUP) as isize) as u32;
    let was_shown = style & WS_VISIBLE == 0 && (old & WS_VISIBLE != 0 || s.lock().shown_early.contains(&h));
    SetWindowLongPtrW(win, GWLP_HWNDPARENT, s.parent);
    game_window::hide_from_taskbar(win);
    // SDL cree puis detruit plusieurs fenetres d'essai (choix du contexte graphique) avant la vraie : mesure, 7 creations pour une
    // seule fenetre de jeu. Une fenetre deja detruite n'est pas retenue.
    if IsWindow(win) == 0 {
        dbg(&format!("fenetre {h:#x} ephemere (deja detruite) : ignoree"));
        s.lock().origin.remove(&h);
        return Adoption::Gone;
    }
    {
        let mut st = s.lock();
        if !st.origin.contains_key(&h) {
            return Adoption::Gone; // rendue au jeu pendant l'adoption (repli) : la restitution, en file derriere nous, la remet en etat
        }
        st.adopted.push(h);
        st.adopted_at.insert(h, std::time::Instant::now());
    }
    // Synchrone, comme les appels precedents : quand il revient, le jeu a traite le rattachement, et le proprietaire que l'appelant
    // relit est celui qui tient vraiment.
    SetWindowPos(win, null_mut(), -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    if IsWindow(win) == 0 {
        return Adoption::Gone;
    }
    if was_shown && IsWindowVisible(win) == 0 {
        dbg(&format!("fenetre {h:#x} affichee par le jeu pendant son adoption : reaffichee (hors ecran)"));
        ShowWindow(win, SW_SHOWNA);
    }
    Adoption::Done
}
