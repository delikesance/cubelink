//! Restitution des fenêtres adoptées.

use super::super::util::{self, clamp16};
use super::super::Shared;
use super::adopt::note_owner;
use super::curtain::launcher_has_focus;
use super::fullscreen::mark_net_fullscreen;
use super::window::{place, raise, Returned};
use crate::guard;
use crate::health::{FallbackReason, HostEvent};
use std::time::Instant;
use x11rb::protocol::xproto::*;

/// Rend sa fenetre au jeu : plus de scene, plus de marques de repli, position visible a l'ecran (au bureau, le gestionnaire de
/// fenetres la reprend avec son cadre). LA fenetre du jeu (et toute fenetre deja affichee) est montree, centree dans la zone de
/// travail ; une fenetre que le jeu n'a pas encore affichee reste cachee, a sa place d'origine : il l'affichera lui-meme.
fn give_back(s: &Shared, r: &Returned, front: bool) {
    let (c, a) = (&s.conn, &s.atoms);
    let g = r.win;
    mark_net_fullscreen(s, g, false);
    let mapped = util::is_mapped(c, g);
    let show = r.main || mapped;
    if !r.origin.transient {
        let _ = c.delete_property(g, a._NET_FRAME_EXTENTS); // le gestionnaire de fenetres les posera lui-meme
        let _ = c.delete_property(g, a.WM_STATE);
    }
    if r.origin.transient {
        let _ = c.delete_property(g, AtomEnum::WM_TRANSIENT_FOR.into());
        let _ = c.delete_property(g, a._MOTIF_WM_HINTS);
        let _ = c.delete_property(g, a._NET_WM_STATE);
    }
    let (ox, oy, ow, oh) = r.origin.rect;
    let (x, y, w, h) = if show || ox <= -30000 || oy <= -30000 {
        guard::returned_rect(util::work_area(c, a, s.root, s.parent), (ow, oh))
    } else {
        (ox, oy, ow, oh)
    };
    if !r.origin.transient {
        let _ = c.reparent_window(g, s.root, clamp16(x), clamp16(y));
    }
    // transitoire : la fenetre n'a jamais quitte le gestionnaire de fenetres (elle est dans SON cadre) ; la reparenter vers la
    // racine la ferait demonter et la laisserait cachee. Le gestionnaire la replace lui-meme a la demande de `place`.
    place(s, g, (x, y, w, h));
    if show {
        raise(s, g);
        if !mapped {
            let _ = c.map_window(g);
        }
        if front {
            let _ = c.set_input_focus(InputFocus::PARENT, g, x11rb::CURRENT_TIME);
        }
    }
}

/// REPLI : rend les fenetres, sur le fil de l'appelant ; a leur retour elles SONT rendues. Emet `Fallback` en dernier.
pub(crate) fn release(s: &Shared, wins: Vec<Returned>, reason: FallbackReason, detail: String) {
    let t = Instant::now();
    let front = launcher_has_focus(s);
    {
        let mut st = s.lock();
        st.stage_mapped = false;
        st.stage_rect = None;
        st.game_rect = None;
    }
    let _ = s.conn.unmap_window(s.stage);
    let alive: Vec<&Returned> = wins.iter().filter(|r| util::exists(&s.conn, r.win)).collect();
    for r in &alive {
        give_back(s, r, front);
    }
    s.flush();
    let _ = s.conn.get_input_focus().ok().and_then(|c| c.reply().ok()); // aller-retour : le serveur a traite les requetes
    s.log(format!(
        "repli ({}) : {} fenetre(s) rendue(s) au jeu en {} ms",
        reason.as_str(),
        alive.len(),
        t.elapsed().as_millis()
    ));
    s.emit(HostEvent::Fallback { reason, detail });
}

/// Le jeu a defait le rattachement d'une fenetre adoptee (il l'a reparentee ailleurs) : refus compte, retente aux battements.
pub(crate) fn reparented_away(s: &Shared, win: u32) {
    if s.lock().adopted.contains(&win) {
        note_owner(s, win);
    }
}
