//! Restitution des fenêtres au jeu.

use super::super::util::hw;
use super::super::Shared;
use super::commands::Cmd;
use super::fix::{returned_style, work_area};
use super::origin::Returned;
use crate::guard::returned_rect;
use crate::health::{FallbackReason, HostEvent};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, SetWindowRgn, MONITOR_DEFAULTTONULL};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Rend sa fenetre au jeu : plus de decoupe, proprietaire et styles d'origine (cadre, bouton de barre des taches), position a
/// l'ecran. LA fenetre du jeu (et toute fenetre deja visible) est montree, centree sur l'ecran du launcher ; une fenetre que le jeu
/// n'a pas encore affichee reste cachee, a sa place d'origine : il l'affichera lui-meme, comme si de rien n'etait. En lancement
/// cache, ou il ne l'affichera jamais, l'appelant marque `main` toute candidate principale (voir `fallback`) : elle est montree.
/// Appels synchrones, dans cet ordre : a leur retour la fenetre EST rendue.
pub(super) unsafe fn give_back(parent: isize, r: &Returned) {
    let g = hw(r.win);
    if IsWindow(g) == 0 {
        return;
    }
    let visible = IsWindowVisible(g) != 0;
    let show = r.main || visible;
    SetWindowRgn(g, null_mut(), 0);
    if visible {
        ShowWindow(g, SW_HIDE); // le shell ne relit le style etendu (bouton de barre des taches) qu'au reaffichage
    }
    SetWindowLongPtrW(g, GWLP_HWNDPARENT, r.origin.owner);
    SetWindowLongPtrW(g, GWL_STYLE, returned_style(r) as isize);
    let ex = if r.main { r.origin.ex & !WS_EX_TOOLWINDOW } else { r.origin.ex };
    SetWindowLongPtrW(g, GWL_EXSTYLE, ex as isize);
    let (ox, oy, ow, oh) = r.origin.rect;
    if show {
        let (x, y, w, h) = returned_rect(work_area(parent), (ow, oh));
        // devant le launcher ; le premier plan seulement si le joueur etait dans le launcher (jamais de vol de focus a une autre application)
        let front = GetForegroundWindow() == hw(parent);
        SetWindowPos(
            g,
            HWND_TOP,
            x,
            y,
            w,
            h,
            SWP_FRAMECHANGED | SWP_SHOWWINDOW | if front { 0 } else { SWP_NOACTIVATE },
        );
        if front {
            SetForegroundWindow(g);
        }
    } else {
        // releve hors ecran (ne devrait pas arriver : la detection precede le garage) : place visible quand meme
        let (x, y, w, h) =
            if ox <= -30000 || oy <= -30000 { returned_rect(work_area(parent), (ow, oh)) } else { (ox, oy, ow, oh) };
        SetWindowPos(g, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// Une fenetre rendue ne l'est plus : hors de tout ecran, a nouveau possedee, cachee alors qu'elle doit se voir, ou sans cadre.
/// Lectures locales. Une fenetre reduite par le joueur est « hors ecran » pour Windows : on n'y touche pas.
pub(super) unsafe fn still_taken(r: &Returned) -> bool {
    let g = hw(r.win);
    if IsWindow(g) == 0 || IsIconic(g) != 0 {
        return false;
    }
    let offscreen = MonitorFromWindow(g, MONITOR_DEFAULTTONULL).is_null();
    let owned = GetWindow(g, GW_OWNER) as isize != r.origin.owner;
    let hidden = r.main && IsWindowVisible(g) == 0;
    let bare = r.main && GetWindowLongPtrW(g, GWL_STYLE) as u32 & WS_CAPTION != WS_CAPTION;
    offscreen || owned || hidden || bare
}

/// Echeances (ms apres la restitution) des verifications : un deplacement asynchrone deja poste au jeu (garage hors ecran, calage)
/// peut etre traite APRES nos appels synchrones, qui passent devant lui dans la file du jeu.
const REASSERT_AT_MS: [u64; 3] = [150, 600, 1500];

pub(super) fn release_now(s: &Shared, wins: Vec<Returned>, reason: FallbackReason, detail: String) {
    let t = Instant::now();
    let alive: Vec<Returned> = wins.into_iter().filter(|r| unsafe { IsWindow(hw(r.win)) } != 0).collect();
    for r in &alive {
        unsafe { give_back(s.parent, r) };
    }
    s.log(format!(
        "repli ({}) : {} fenetre(s) rendue(s) au jeu en {} ms",
        reason.as_str(),
        alive.len(),
        t.elapsed().as_millis()
    ));
    s.emit(HostEvent::Fallback { reason, detail });
    if alive.is_empty() {
        return;
    }
    let tx = s.game.clone();
    let _ = std::thread::Builder::new().name("cubelink-host-reassert".into()).spawn(move || {
        let mut slept = 0;
        for at in REASSERT_AT_MS {
            std::thread::sleep(Duration::from_millis(at - slept));
            slept = at;
            if tx.send(Cmd::Reassert(alive.clone())).is_err() {
                return;
            }
        }
    });
}
