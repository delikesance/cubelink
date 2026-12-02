//! Découpe de la fenêtre (bande du panneau « en jeu »).

use super::super::Shared;
use super::serve::ours;
use std::time::Instant;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Decoupe la bande de droite de la fenetre du jeu : le launcher (dessous) y apparait, le reste du jeu reste visible et intact.
/// Sans panneau : region PLEINE, jamais aucune region. En plein ecran, une fenetre sans region qui couvre l'ecran est affichee
/// par Windows sans composition (« independent flip ») ; en sortir, ou poser une premiere region, coute une image noire (vu
/// par le joueur a chaque Ctrl+Maj+C, en plein ecran seulement). Avec une region permanente, ouvrir le panneau n'en change que
/// la forme.
unsafe fn apply_region(g: HWND, w: i32, h: i32, pw: i32) {
    let keep = if pw > 0 && pw < w { w - pw } else { w };
    SetWindowRgn(g, CreateRectRgn(0, 0, keep, h), 1);
}

/// Duree du glissement de la bande du panneau ; meme duree et meme courbe que le panneau cote interface (`overlay.css`).
const REGION_SLIDE: std::time::Duration = std::time::Duration::from_millis(180);

/// Pur : largeur de bande a l'instant `t` (0..=1) d'un glissement de `from` a `to`, sortie douce (cubique).
pub(crate) fn region_step(from: i32, to: i32, t: f32) -> i32 {
    let t = t.clamp(0.0, 1.0);
    let e = 1.0 - (1.0 - t).powi(3);
    from + ((to - from) as f32 * e).round() as i32
}

/// Fait glisser la bande decoupee de `from` a `to` (~60 images/s), puis pose la decoupe finale. Sur ce fil (celui de la fenetre
/// du jeu) : `SetWindowRgn` attend le jeu. S'interrompt si la fenetre n'est plus a nous (jeu ferme, repli).
pub(super) unsafe fn animate_region(s: &Shared, g: HWND, w: i32, h: i32, from: i32, to: i32) {
    if from != to && from >= 0 && to >= 0 {
        let start = Instant::now();
        loop {
            let t = start.elapsed().as_secs_f32() / REGION_SLIDE.as_secs_f32();
            if t >= 1.0 || IsWindow(g) == 0 || !ours(s, g as isize) {
                break;
            }
            apply_region(g, w, h, region_step(from, to, t));
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
    }
    apply_region(g, w, h, to);
}
