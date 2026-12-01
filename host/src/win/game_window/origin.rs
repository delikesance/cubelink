//! État d'origine d'une fenêtre de jeu, de quoi la rendre.

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Bits de cadre seuls : leur retour (plein ecran quitte, F11) est ce qui declenche une correction. `WS_POPUP` n'en fait PAS partie :
/// le mode integre le pose lui-meme, le tester ici relancerait la correction a chaque synchronisation.
pub(crate) const FRAME_BITS: u32 =
    WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_BORDER | WS_DLGFRAME;

/// Bits de style a retirer a une fenetre de jeu adoptee (legende, bordures, boutons).
pub(crate) const STRIP: u32 = WS_POPUP | FRAME_BITS;

/// Une fenetre du jeu telle qu'elle etait AVANT qu'on y touche (releve a sa detection) : ce qu'il faut pour la rendre.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Origin {
    pub style: u32,
    pub ex: u32,
    pub owner: isize,
    /// Rectangle ecran (x, y, largeur, hauteur).
    pub rect: (i32, i32, i32, i32),
}

impl Origin {
    /// Lectures locales (aucun message vers le jeu) : utilisable depuis le fil de surveillance, verrou d'etat tenu.
    pub(crate) unsafe fn of(win: HWND) -> Origin {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(win, &mut r);
        Origin {
            style: GetWindowLongPtrW(win, GWL_STYLE) as u32,
            ex: GetWindowLongPtrW(win, GWL_EXSTYLE) as u32,
            owner: GetWindow(win, GW_OWNER) as isize,
            rect: (r.left, r.top, r.right - r.left, r.bottom - r.top),
        }
    }
}

/// Une fenetre a rendre au jeu.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Returned {
    pub win: isize,
    pub origin: Origin,
    /// LA fenetre du jeu : rendue visible et avec un cadre quoi qu'il arrive (les autres gardent leur visibilite).
    pub main: bool,
}
