//! Rideau : affichage, fenêtre et repeinte des zones exposées.

use super::super::curtain_window;
use super::super::debug::dbg;
use super::super::util::hw;
use super::super::{guard_tick, run_if, shared, watch, Exposed, Shared, WM_APP_RAISE, WM_APP_SYNC};
use super::placement::{settle_pose, sync, to_screen};
use crate::flow::{Cadence, Effect};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Le rideau se ferme (ou change de texte) : minuteur rapide, calage, rideau affiche et dessine tout de suite.
pub(super) unsafe fn curtain_on(s: &Shared) {
    let c = s.curtain();
    curtain_window::set_tick(c, Cadence::Fast);
    sync(s);
    // au-dessus de tout seulement si le joueur est dans le launcher ou le jeu (sinon : juste au-dessus du launcher)
    let fg = GetForegroundWindow();
    let cur = s.lock().current;
    let ours = fg == hw(s.parent) || cur.is_some_and(|g| hw(g) == fg);
    let (after, flag) = if ours { (HWND_TOP, 0) } else { (null_mut(), SWP_NOZORDER) };
    SetWindowPos(c, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | flag);
    curtain_window::present(s, c);
}

pub(super) unsafe extern "system" fn curtain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(s) = shared() else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_APP_RAISE => {
            // une nouvelle fenetre se place au-dessus de tout, rideau compris : tant qu'elle n'est pas adoptee (le jeu ne repond pas pendant
            // son chargement), le rideau la recouvre au lieu de la laisser visible, blanche et avec son cadre
            let g = lp as HWND;
            if IsWindowVisible(hwnd) != 0 && IsWindow(g) != 0 {
                let prev = GetWindow(g, GW_HWNDPREV);
                let after = if prev.is_null() { HWND_TOP } else { prev };
                if after != hwnd {
                    SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            0
        }
        WM_APP_SYNC => {
            curtain_window::sync_taken();
            if curtain_window::tick_is_off() {
                curtain_window::set_tick(hwnd, Cadence::Slow);
            }
            sync(s);
            0
        }
        WM_TIMER => {
            if curtain_window::too_soon() {
                curtain_window::frame_taken();
                return 0;
            }
            // panneaux fermes : la machine bascule sans que le joueur voie la coupure (jeu <-> launcher)
            let t0 = std::time::Instant::now();
            let todo = curtain_window::tick(s);
            let t1 = t0.elapsed();
            run_if(s, &todo, |e| matches!(e, Effect::PlaceGame | Effect::HideGame));
            settle_pose(s, false);
            let t2 = t0.elapsed();
            sync(s);
            let t3 = t0.elapsed();
            curtain_window::finish_tick(s, hwnd, &todo);
            let t4 = t0.elapsed();
            if t4.as_millis() >= 30 {
                dbg(&format!(
                    "battement lent : machine {} ms, effets {} ms, calage {} ms, dessin {} ms",
                    t1.as_millis(),
                    (t2 - t1).as_millis(),
                    (t3 - t2).as_millis(),
                    (t4 - t3).as_millis()
                ));
            }
            // au repos : filet de securite lent (adoption tardive, styles reposes par le jeu) ; en animation : 16 ms ; ni animation ni
            // jeu : plus aucun reveil (relance par la fermeture du rideau / `watch`)
            for e in &todo.effects {
                if let Effect::Timer(cadence) = *e {
                    curtain_window::set_tick(hwnd, cadence);
                    if cadence == Cadence::Slow {
                        watch::scan_adopt(s);
                    }
                }
            }
            cover_exposed(s);
            // en dernier : un repli referme le rideau et remet lui-meme le minuteur en cadence rapide
            guard_tick(s);
            0
        }
        WM_ERASEBKGND => 1,
        // le contenu est pousse par `present` (fenetre a transparence par pixel) ; la souris traverse le rideau
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// `a` est au-dessus de `b` dans l'ordre Z. Lectures locales ; parcours borne (une fenetre de jeu qui vient de s'afficher est en
/// haut de la pile : quelques pas).
unsafe fn above(a: HWND, b: HWND) -> bool {
    let mut w = b;
    for _ in 0..4096 {
        w = GetWindow(w, GW_HWNDPREV);
        if w.is_null() {
            return false;
        }
        if w == a {
            return true;
        }
    }
    false
}

/// Duree au bout de laquelle une fenetre de jeu visible sans etre rattachee est signalee au journal (pas sur un etat fugitif :
/// une adoption normale prend quelques millisecondes).
const EXPOSED_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

/// Fenetre de jeu AFFICHEE par le jeu avant son rattachement, quand son fil ne pompe plus ses messages (mesure : NeoForge, 20 s
/// pendant le chargement des mods). Le garage hors ecran et l'adoption attendent ce fil : on ne peut ni la deplacer ni lui
/// retirer son cadre. Reste a la COUVRIR : le rideau, qui est a nous, est remis juste au-dessus d'elle dans l'ordre Z chaque fois
/// qu'elle repasse devant (le jeu se met au premier plan en s'affichant, APRES la remontee faite a sa creation). Ce qui deborde de
/// la zone de jeu reste visible : le journal le dit. A chaque battement du rideau (fil de l'interface), au plus dix fois par seconde.
pub(crate) unsafe fn cover_exposed(s: &Shared) {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let now = std::time::Instant::now();
    {
        let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if l.is_some_and(|t| now.saturating_duration_since(t) < std::time::Duration::from_millis(100)) {
            return;
        }
        *l = Some(now);
    }
    let (wins, view) = {
        let st = s.lock();
        if st.fell_back || st.pids.is_empty() {
            return;
        }
        (st.origin.keys().copied().collect::<Vec<isize>>(), st.view)
    };
    let curtain = s.curtain();
    let covering = IsWindowVisible(curtain) != 0;
    for w in wins {
        let g = hw(w);
        let exposed = IsWindow(g) != 0
            && IsWindowVisible(g) != 0
            && GetWindow(g, GW_OWNER) as isize != s.parent
            && !MonitorFromWindow(g, MONITOR_DEFAULTTONULL).is_null();
        if exposed && covering && !above(curtain, g) {
            let prev = GetWindow(g, GW_HWNDPREV);
            SetWindowPos(
                curtain,
                if prev.is_null() { HWND_TOP } else { prev },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let report = {
            let mut st = s.lock();
            if !st.origin.contains_key(&w) {
                continue; // rendue ou oubliee entre-temps
            }
            if !exposed {
                if st.exposed.get(&w).is_some_and(|e| !e.logged) {
                    st.exposed.remove(&w); // etat fugitif : le constat repartira de zero
                }
                continue;
            }
            let e = st.exposed.entry(w).or_insert(Exposed { since: now, logged: false });
            let report = !e.logged && now.saturating_duration_since(e.since) >= EXPOSED_AFTER;
            e.logged |= report;
            report
        };
        if report {
            let mut r: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            GetWindowRect(g, &mut r);
            let rect = (r.left, r.top, r.right - r.left, r.bottom - r.top);
            let spill = match to_screen(s, view) {
                Some(zone) if !crate::guard::overflows(rect, zone) => "dans la zone de jeu",
                _ => "DEBORDE de la zone de jeu",
            };
            let cover = if covering { "rideau maintenu au-dessus" } else { "rideau ouvert, rien ne la couvre" };
            s.log(format!("fenetre du jeu affichee avant son rattachement : le jeu ne repond pas, {cover} (fenetre {} x {} en ({}, {}), {spill})", rect.2, rect.3, rect.0, rect.1));
        }
    }
}
