//! Adoption de la fenêtre du jeu.

use super::super::util;
use super::super::{dbg, mark_shown, Shared};
use super::sync::{mark_managed, notify_game};
use super::window::{place, Origin};
use crate::guard;
use crate::health::HostEvent;
use std::time::Instant;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

/// Adoption : la fenetre est garee hors ecran puis reparentee dans la scene (cachee) avant d'avoir pu etre vue par le joueur.
/// Appelee depuis le fil des evenements (ou le balayage), des que la fenetre est reconnue pour etre celle du jeu.
pub(crate) fn adopt(s: &Shared, win: u32, how: &str) {
    let t = Instant::now();
    let c = &s.conn;
    let Some(rect) = util::screen_rect(c, s.root, win) else { return };
    let mapped = util::is_mapped(c, win);
    let class = util::class_name(c, win);
    {
        let mut st = s.lock();
        if st.fell_back || st.pids.is_empty() || st.origin.contains_key(&win) {
            return;
        }
        st.origin.insert(win, Origin { rect, transient: false });
    }
    s.log(format!("fenetre detectee ({how}) : classe {class}, {} x {} en ({}, {})", rect.2, rect.3, rect.0, rect.1));
    // gare hors ecran puis rattache : les deux requetes partent ensemble
    place(s, win, (-32000, -32000, rect.2, rect.3));
    // Avec un gestionnaire de fenetres (Mutter/XWayland surtout), une fenetre reparentee n'est plus geree : le focus clavier
    // que nous lui donnons est repris par le launcher en quelques instants, le jeu se met en pause et ne recoit plus rien.
    // On prefere alors la fenetre transitoire (le gestionnaire la focalise normalement) ; CUBELINK_X11_REPARENT=1 force le reparentage.
    let reparented = if s.wm_present && std::env::var_os("CUBELINK_X11_REPARENT").is_none() {
        Err("fenetre geree par le gestionnaire de fenetres".to_string())
    } else {
        c.reparent_window(win, s.stage, 0, 0)
            .map_err(|e| e.to_string())
            .and_then(|k| k.check().map_err(|e| e.to_string()))
    };
    if !util::exists(c, win) {
        dbg(&format!("fenetre {win:#x} ephemere (deja detruite) : ignoree"));
        s.lock().origin.remove(&win);
        return;
    }
    if let Err(e) = reparented {
        dbg(&format!("pas de reparentage ({e}) : WM_TRANSIENT_FOR"));
        transient(s, win);
    }
    {
        let mut st = s.lock();
        if !st.origin.contains_key(&win) {
            return; // rendue au jeu pendant l'adoption (repli) : la restitution l'a remise en etat
        }
        st.adopted.push(win);
        st.adopted_at.insert(win, Instant::now());
    }
    let owned = note_owner(s, win);
    if owned && !s.lock().origin.get(&win).is_some_and(|o| o.transient) {
        mark_managed(s, win);
        notify_game(s, win, true); // ICCCM : apres un reparentage, le client recoit sa geometrie
    }
    s.log(format!(
        "fenetre {class} adoptee en {} ms{}",
        t.elapsed().as_millis(),
        if owned { "" } else { " (rattachement refuse)" }
    ));
    if mapped && owned && guard::main_sized(rect.2, rect.3) {
        shown(s, win); // deja affichee (adoption tardive) : equivalent d'un affichage
    }
}

/// `_MOTIF_WM_HINTS` « aucune decoration » : drapeau `MWM_HINTS_DECORATIONS` (2), fonctions 0, decorations 0.
pub(super) const MOTIF_UNDECORATED: [u32; 5] = [2, 0, 0, 0, 0];

/// Pur : les `_MOTIF_WM_HINTS` lus (`None` : absents) laissent-ils le gestionnaire de fenetres decorer la fenetre ? Alors il faut
/// les rendre. GLFW (Minecraft 1.21, LWJGL 3.3) les ECRIT lui-meme apres l'adoption (`decorations : toutes`) : Mutter pose alors
/// un cadre avec barre de titre qui deborde de la zone de jeu et recouvre le launcher, panneau compris.
pub(crate) fn motif_needs_reset(current: Option<&[u32]>) -> bool {
    current != Some(&MOTIF_UNDECORATED[..])
}

/// Le jeu transitoire a reecrit ses `_MOTIF_WM_HINTS` : on remet « aucune decoration » (sans effet quand ils sont deja bons, ce
/// qui evite de se repondre a soi-meme : notre propre ecriture declenche aussi un evenement de propriete).
pub(crate) fn keep_undecorated(s: &Shared, win: u32) {
    let transient = {
        let st = s.lock();
        st.adopted.contains(&win) && st.origin.get(&win).is_some_and(|o| o.transient)
    };
    if !transient {
        return;
    }
    let a = &s.atoms;
    let current = util::prop32(&s.conn, win, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, 5);
    if !motif_needs_reset(current.as_deref()) {
        return;
    }
    let _ = s.conn.change_property32(PropMode::REPLACE, win, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &MOTIF_UNDECORATED);
    s.flush();
    s.log("le jeu a remis ses decorations : retirees de nouveau".to_string());
}

/// Repli du reparentage refuse : la fenetre devient transitoire du launcher, sans decoration ni bouton de barre des taches.
pub(super) fn transient(s: &Shared, win: u32) {
    let (c, a) = (&s.conn, &s.atoms);
    let _ = c.change_property32(PropMode::REPLACE, win, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[s.parent]);
    let _ = c.change_property32(PropMode::REPLACE, win, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &MOTIF_UNDECORATED); // decorations : aucune
    let _ = c.change_property32(
        PropMode::REPLACE,
        win,
        a._NET_WM_STATE,
        AtomEnum::ATOM,
        &[a._NET_WM_STATE_SKIP_TASKBAR, a._NET_WM_STATE_SKIP_PAGER],
    );
    if util::is_mapped(c, win) {
        let ev = ClientMessageEvent::new(
            32,
            win,
            a._NET_WM_STATE,
            [1, a._NET_WM_STATE_SKIP_TASKBAR, a._NET_WM_STATE_SKIP_PAGER, 1, 0],
        );
        let _ = c.send_event(false, s.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev);
    }
    if let Some(o) = s.lock().origin.get_mut(&win) {
        o.transient = true;
    }
    s.flush();
}

/// La fenetre est-elle bien tenue par la scene (ou transitoire du launcher) ? Sinon : refus compte (`guard::verdict`).
pub(crate) fn note_owner(s: &Shared, win: u32) -> bool {
    let transient = s.lock().origin.get(&win).is_some_and(|o| o.transient);
    let owner = util::parent_of(&s.conn, win);
    let owned = if transient {
        util::prop32(&s.conn, win, AtomEnum::WM_TRANSIENT_FOR.into(), AtomEnum::WINDOW, 1)
            .is_some_and(|v| v.first() == Some(&s.parent))
    } else {
        owner == Some(s.stage)
    };
    let mut st = s.lock();
    if !st.origin.contains_key(&win) {
        st.refused.remove(&win);
        return true;
    }
    if owned {
        return true; // un refus deja constate n'est oublie qu'apres un moment de calme (`guard_tick`)
    }
    let now = Instant::now();
    let r = st.refused.entry(win).or_insert(super::super::Refused { since: now, attempts: 0, asked: now, bad_at: now });
    r.attempts += 1;
    r.bad_at = now;
    drop(st);
    s.log(format!(
        "rattachement refuse : parent de la fenetre = {:#x} (attendu {:#x}), nouvelles tentatives",
        owner.unwrap_or(0),
        s.stage
    ));
    false
}

/// Nouvelle tentative de rattachement d'une fenetre refusee.
pub(crate) fn retry(s: &Shared, win: u32) {
    if !util::exists(&s.conn, win) {
        return;
    }
    let transient = s.lock().origin.get(&win).is_some_and(|o| o.transient);
    if transient || util::parent_of(&s.conn, win) == Some(s.stage) {
        return;
    }
    // la suite est asynchrone : le jeu qui refuse le fait apres coup, `reparented_away` compte alors la tentative
    place(s, win, (-32000, -32000, 10, 10));
    let _ = s.conn.reparent_window(win, s.stage, 0, 0).map_err(|_| ()).and_then(|k| k.check().map_err(|_| ()));
    s.lock().game_rect = None;
}

/// Annonce `HostEvent::Adopted` (une fois par lancement) : `win` est LA fenetre du jeu, affichee et dans la scene.
pub(crate) fn announce(s: &Shared, win: u32) {
    let class = util::class_name(&s.conn, win);
    let transient = s.lock().origin.get(&win).is_some_and(|o| o.transient);
    if !util::exists(&s.conn, win) || (!transient && util::parent_of(&s.conn, win) != Some(s.stage)) {
        return;
    }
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

/// LA fenetre du jeu vient d'etre affichee par le jeu.
pub(crate) fn shown(s: &Shared, win: u32) {
    {
        let mut st = s.lock();
        let main = st.origin.get(&win).is_some_and(|o| guard::main_sized(o.rect.2, o.rect.3));
        if st.fell_back || st.current.is_some() || !main || !st.adopted.contains(&win) {
            return;
        }
        mark_shown(&mut st, win);
    }
    s.log(format!("fenetre du jeu ({}) affichee par le jeu", util::class_name(&s.conn, win)));
    announce(s, win);
}
