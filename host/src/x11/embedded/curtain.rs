//! Rideau posé sur la Scène.

use super::super::util;
use super::super::{curtain_window, Shared};
use super::sync::sync;
use super::window::{raise, to_screen};
use crate::flow::Cadence;
use std::time::Instant;
use x11rb::protocol::xproto::*;

fn map_curtain(s: &Shared) -> bool {
    let view = s.lock().view;
    if to_screen(s, view).is_none() || !launcher_has_focus(s) {
        return false; // launcher reduit, cache ou en arriere-plan : rien a couvrir (il sera montre au battement suivant)
    }
    if !s.curtain_mapped.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let _ = s.conn.map_window(s.curtain);
    }
    raise(s, s.curtain);
    true
}

/// Le rideau se ferme (ou change de texte) : minuteur rapide, calage, rideau affiche et dessine tout de suite.
pub(crate) fn curtain_on(s: &Shared) {
    curtain_window::set_tick(s, Cadence::Fast);
    sync(s);
    if map_curtain(s) {
        curtain_window::present(s);
    }
}

pub(crate) fn curtain_off(s: &Shared) {
    if s.curtain_mapped.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let _ = s.conn.unmap_window(s.curtain);
    }
}

/// Un gestionnaire de fenetres qui remonte le launcher (clic) le met au-dessus du rideau : il est remonte, au plus dix fois par
/// seconde. Montre aussi le rideau si le launcher vient de redevenir visible alors qu'il devait l'etre.
pub(crate) fn keep_curtain_on_top(s: &Shared) {
    static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let now = Instant::now();
    {
        let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if l.is_some_and(|t| now.saturating_duration_since(t) < std::time::Duration::from_millis(100)) {
            return;
        }
        *l = Some(now);
    }
    let wanted = s.lock().machine.flow().curtain_on();
    let mapped = s.curtain_mapped.load(std::sync::atomic::Ordering::SeqCst);
    let view = s.lock().view;
    if !wanted {
        if mapped {
            curtain_off(s); // la machine ne le veut plus (ouverture faite, repli) : jamais de rideau oublie
            s.flush();
        }
        return;
    }
    // Le rideau ne couvre QUE la zone de jeu du launcher, et seulement tant que le launcher est visible ET la fenetre active : launcher
    // reduit, cache, ou Alt+Tab vers une autre application, il disparait (il revient avec le launcher).
    let shown = to_screen(s, view).is_some() && launcher_has_focus(s);
    if !shown {
        if mapped {
            curtain_off(s);
            s.flush();
        }
    } else if !mapped {
        if map_curtain(s) {
            curtain_window::present(s);
        }
    } else {
        let top = s.conn.query_tree(s.root).ok().and_then(|c| c.reply().ok()).and_then(|t| t.children.last().copied());
        if top.is_some_and(|t| t != s.curtain) {
            raise(s, s.curtain);
        }
    }
}

/// Le launcher (ou son jeu) est-il la fenetre active ? Fenetre du focus clavier : le launcher, la scene, le jeu, ou n'importe quelle
/// fenetre du MEME cadre de premier niveau. Sans gestionnaire de fenetres, le focus suit la souris : vrai. Avec lui, `None` /
/// `PointerRoot` ou la fenetre d'une autre application : faux (le rideau ne passe jamais par-dessus une autre application).
pub(super) fn launcher_has_focus(s: &Shared) -> bool {
    let Some(f) = s.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).map(|r| r.focus) else { return false };
    if f <= 1 {
        return !s.wm_present;
    }
    if s.own(f) || s.lock().adopted.contains(&f) {
        return true;
    }
    match (util::toplevel_of(&s.conn, s.root, f), util::toplevel_of(&s.conn, s.root, s.parent)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}
