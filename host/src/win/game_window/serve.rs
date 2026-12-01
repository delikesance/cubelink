//! Le fil du jeu : exécution des commandes.

use super::super::debug::dbg;
use super::super::util::{class_name, hw};
use super::super::{shared, Shared};
use super::adoption::{adopt_now, strip_frame};
use super::commands::{Cmd, FIX_QUEUED, PLACE, PLACE_QUEUED};
use super::fix::fix_now;
use super::giveback::{give_back, release_now, still_taken};
use super::origin::{Origin, Returned};
use super::region::animate_region;
use std::ptr::null_mut;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Instant;
use windows_sys::Win32::Graphics::Gdi::SetWindowRgn;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Demarre le fil (une fois, a la creation de l'etat partage).
pub(crate) fn spawn(rx: mpsc::Receiver<Cmd>) -> Result<(), String> {
    std::thread::Builder::new()
        .name("cubelink-host-game".into())
        .spawn(move || serve(rx))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `win` est toujours une fenetre de jeu dont on s'occupe. Faux des qu'elle a ete rendue (repli) ou que son jeu est parti : une
/// commande mise en file juste avant ne doit pas lui retirer a nouveau son cadre ni la deplacer.
pub(super) fn ours(s: &Shared, win: isize) -> bool {
    s.lock().origin.contains_key(&win)
}

fn serve(rx: mpsc::Receiver<Cmd>) {
    while let Ok(cmd) = rx.recv() {
        let Some(s) = shared() else { continue };
        handle(s, cmd);
    }
}

/// Execute UNE commande sur le fil du jeu.
fn handle(s: &Shared, cmd: Cmd) {
    match cmd {
        Cmd::Adopt(win) => {
            if ours(s, win) {
                adopt_now(s, win);
            }
        }
        Cmd::Fix { win, parent, region } => run_fix(s, win, parent, region),
        Cmd::Show { win, after, rect } => run_show(s, win, after, rect),
        Cmd::Rescue { win, gen } => run_rescue(s, win, gen),
        Cmd::Hide(win) => run_hide(s, win),
        Cmd::Place => run_place(s),
        Cmd::Foreground(win) => run_foreground(win),
        Cmd::ClearRegion(wins) => run_clear_region(s, wins),
        Cmd::Release { wins, reason, detail } => release_now(s, wins, reason, detail),
        Cmd::Reassert(wins) => run_reassert(s, wins),
    }
}

fn run_fix(s: &Shared, win: isize, parent: isize, region: Option<(i32, i32, i32)>) {
    // jamais sur une fenetre a qui on a demande de se fermer : elle se defait, il n'y a plus rien a corriger
    if ours(s, win) && !s.lock().close_asked {
        unsafe { fix_now(s, hw(win), parent, region) };
    }
    FIX_QUEUED.store(false, Ordering::SeqCst);
}

fn run_show(s: &Shared, win: isize, after: isize, rect: (i32, i32, i32, i32)) {
    let (x, y, w, h) = rect;
    if ours(s, win) {
        unsafe {
            // Le cadre D'ABORD, la ou est la fenetre (hors ecran avant sa premiere pose), puis la pose : une fenetre a
            // qui le jeu a remis son cadre depuis l'adoption (mesure : NeoForge) n'est jamais amenee sur la zone avec
            // lui. Synchrone, sur ce fil : la pose, postee ensuite, passe forcement apres.
            if strip_frame(hw(win)) {
                s.log("cadre remis par le jeu avant la pose : retire hors ecran, puis pose");
            }
            SetWindowPos(hw(win), hw(after), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS);
        }
    }
}

fn run_rescue(s: &Shared, win: isize, gen: u64) {
    unsafe {
        let g = hw(win);
        if s.lock().gen == gen && IsWindow(g) != 0 && IsWindowVisible(g) == 0 {
            give_back(s.parent, &Returned { win, origin: Origin::of(g), main: true });
            s.lock().released.push(win);
            s.log(format!(
                "lancement cache : fenetre du jeu ({}) montree hors de la Scene (le jeu ne l'aurait jamais affichee)",
                class_name(g)
            ));
        }
    }
}

fn run_hide(s: &Shared, win: isize) {
    if ours(s, win) {
        unsafe {
            SetWindowPos(
                hw(win),
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW | SWP_ASYNCWINDOWPOS,
            )
        };
    }
}

fn run_place(s: &Shared) {
    PLACE_QUEUED.store(false, Ordering::SeqCst);
    let p = std::mem::take(&mut *PLACE.lock().unwrap_or_else(|e| e.into_inner()));
    unsafe {
        if let Some((win, (x, y, w, h))) = p.rect.filter(|(win, _)| ours(s, *win)) {
            SetWindowPos(hw(win), null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
        if let Some((win, after)) = p.below.filter(|(win, _)| ours(s, *win)) {
            SetWindowPos(hw(win), hw(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }
}

fn run_foreground(win: isize) {
    let t = Instant::now();
    let ok = unsafe { SetForegroundWindow(hw(win)) } != 0;
    let ms = t.elapsed().as_millis();
    if !ok || ms >= 50 {
        dbg(&format!("premier plan : {} en {ms} ms", if ok { "accorde" } else { "REFUSE" }));
    }
}

fn run_clear_region(s: &Shared, wins: Vec<isize>) {
    for g in wins.into_iter().filter(|g| ours(s, *g)) {
        let (cur, (w, h, pw)) = {
            let st = s.lock();
            (st.current == Some(g), st.region)
        };
        unsafe {
            if cur && w > 0 {
                // LA fenetre du jeu : la bande se referme en glissant (le panneau s'efface dans le meme temps), la
                // region redevient pleine
                animate_region(s, hw(g), w, h, pw, 0);
                s.lock().region = (w, h, 0);
            } else {
                SetWindowRgn(hw(g), null_mut(), 1);
            }
        }
    }
}

fn run_reassert(s: &Shared, wins: Vec<Returned>) {
    let mut again = 0;
    for r in &wins {
        unsafe {
            if still_taken(r) {
                give_back(s.parent, r);
                again += 1;
            }
        }
    }
    if again > 0 {
        s.log(format!("repli : {again} fenetre(s) rendue(s) a nouveau (un deplacement en attente l'avait reprise)"));
    }
}
