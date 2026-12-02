//! Demandes adressées au fil du jeu (mise en file).

use super::super::Shared;
use super::commands::{Cmd, FIX_QUEUED, PLACE, PLACE_QUEUED};
use super::origin::Returned;
use crate::health::{FallbackReason, HostEvent};
use std::sync::atomic::Ordering;
use std::sync::mpsc;

/// Met en file l'adoption de `win`.
pub(crate) fn adopt(s: &Shared, win: isize) {
    let _ = s.game.send(Cmd::Adopt(win));
}

/// Met en file une correction de la fenetre du jeu, sauf si une autre attend deja (fusion : une seule a la fois).
pub(crate) fn request_fix(s: &Shared, win: isize, parent: isize, region: Option<(i32, i32, i32)>) {
    if FIX_QUEUED.swap(true, Ordering::SeqCst) {
        return;
    }
    if s.game.send(Cmd::Fix { win, parent, region }).is_err() {
        FIX_QUEUED.store(false, Ordering::SeqCst);
    }
}

/// Met en file l'affichage de la fenetre du jeu sur `rect`, sous `after`.
///
/// Pourquoi aucun `SetWindowPos` sur la fenetre du jeu ne part du fil de l'interface : `SWP_ASYNCWINDOWPOS` ne poste la demande que
/// si les deux fils ont des files d'entrees DIFFERENTES ; or une fenetre possedee partage celle de son proprietaire. Depuis le fil de
/// l'interface l'appel est donc synchrone (mesure : ~81 ms par battement pendant le chargement du jeu, jusqu'a 1,2 s). Ce fil-ci n'a
/// aucune fenetre : sa file est distincte, l'appel y est vraiment asynchrone.
pub(crate) fn show(s: &Shared, win: isize, after: isize, rect: (i32, i32, i32, i32)) {
    let _ = s.game.send(Cmd::Show { win, after, rect });
}

/// Met en file le masquage de la fenetre du jeu.
pub(crate) fn hide(s: &Shared, win: isize) {
    let _ = s.game.send(Cmd::Hide(win));
}

/// Demande un calage de la fenetre du jeu : nouveau rectangle et/ou remise sous `below`. Fusionne avec la demande en attente.
pub(crate) fn place(s: &Shared, win: isize, rect: Option<(i32, i32, i32, i32)>, below: Option<isize>) {
    {
        let mut p = PLACE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = rect {
            p.rect = Some((win, r));
        }
        if let Some(b) = below {
            p.below = Some((win, b));
        }
    }
    if !PLACE_QUEUED.swap(true, Ordering::SeqCst) && s.game.send(Cmd::Place).is_err() {
        PLACE_QUEUED.store(false, Ordering::SeqCst);
    }
}

/// Met en file l'affichage, hors Scene, d'une fenetre du jeu restee cachee (lancement cache).
pub(crate) fn rescue(s: &Shared, win: isize, gen: u64) {
    let _ = s.game.send(Cmd::Rescue { win, gen });
}

/// Met en file le passage de `win` au premier plan. Le premier plan change la fenetre active : files d'entrees attachees
/// (fenetre possedee), l'appel attend que le fil du jeu reponde ; mesure : jusqu'a ~3 s de gel du fil appelant pendant le chargement.
pub(crate) fn foreground(s: &Shared, win: isize) {
    let _ = s.game.send(Cmd::Foreground(win));
}

/// Met en file le retrait de la decoupe de `wins`.
pub(crate) fn clear_region(s: &Shared, wins: Vec<isize>) {
    if !wins.is_empty() {
        let _ = s.game.send(Cmd::ClearRegion(wins));
    }
}

/// Met en file la restitution de `wins` ; `HostEvent::Fallback` est emis quand elles sont REELLEMENT rendues (un jeu qui ne pompe
/// pas ses messages retarde donc l'annonce : on n'annonce jamais « ton jeu est dans sa propre fenetre » avant que ce soit vrai).
pub(crate) fn release(s: &Shared, wins: Vec<Returned>, reason: FallbackReason, detail: String) {
    if let Err(mpsc::SendError(Cmd::Release { reason, detail, .. })) =
        s.game.send(Cmd::Release { wins, reason, detail })
    {
        // fil arrete (ne devrait pas arriver) : l'appelant doit quand meme apprendre que la Scene a renonce
        s.emit(HostEvent::Fallback { reason, detail });
    }
}
