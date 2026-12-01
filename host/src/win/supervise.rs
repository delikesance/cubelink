//! Surveillance du jeu : apparition, révélation, repli et battement de garde.

use super::debug::dbg;
use super::effects::{dispatch, run};
use super::game_window::{Origin, Returned};
use super::state::{Shared, State};
use super::util::hw;
use super::{debug, game_window, util};
use super::{embedded, watch};
use crate::flow::{Event, CAPTION_TO_LAUNCHER};
use crate::guard::{self, Watched, ADOPTION_RETRY};
use crate::health::FallbackReason;
use std::time::Instant;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// LA fenetre du jeu vient d'apparaitre (affichee par le jeu apres son adoption, ou deja visible a l'adoption).
pub(super) fn mark_shown(st: &mut State, win: isize) {
    st.current = Some(win);
    st.shown_at = Some(Instant::now());
    if let Some(t) = st.tracker.as_mut() {
        t.window_shown();
    }
    dispatch(st, Event::WindowShown); // aucun effet : la pose se fait au battement suivant, sur le fil de l'interface
}

/// Ouverture du rideau demandee (sur le fil de l'interface).
pub(super) unsafe fn on_reveal(s: &Shared, host: HWND, cancel: bool) {
    let visible = debug::dbg_on() && IsWindowVisible(host) != 0;
    let todo = {
        let mut st = s.lock();
        if debug::dbg_on() {
            dbg(&format!(
                "ouverture demandee : zone visible={visible} vue={:?} adoptees={} courante={:?}",
                st.machine.view(),
                st.adopted.len(),
                st.current
            ));
        }
        if !cancel && st.pose_pending {
            // ouverture demandee pendant l'attente de la premiere pose : on pose tout de suite (le rideau ne s'ouvre pas sur du vide)
            drop(st);
            embedded::settle_pose(s, true);
            st = s.lock();
        }
        if cancel {
            st.close_asked = false; // le jeu ne s'est pas ferme : il reste dans la Scene, corrections comprises
        }
        dispatch(&mut st, if cancel { Event::CancelClose } else { Event::Reveal })
    };
    run(s, &todo);
}

/// REPLI : la Scene renonce pour le lancement en cours. Toute fenetre du jeu deja touchee lui est rendue (sur le fil de la fenetre
/// du jeu), la surveillance s'arrete, le rideau se rouvre sur le launcher, puis `HostEvent::Fallback` est emis, une seule fois.
/// Faux (sans effet) s'il n'y a pas de jeu surveille ou si le repli a deja eu lieu. Appelable de n'importe quel fil.
pub(super) fn fallback(s: &Shared, reason: FallbackReason, detail: String) -> bool {
    // Lancement cache : avant de conclure, balayage des fenetres du jeu, CACHEES comprises. Une fenetre principale que la
    // surveillance n'aurait jamais vue (hooks refuses, fenetre creee avant eux) est rendue, donc montree, comme les autres.
    let unseen: Vec<isize> = {
        let pids = {
            let st = s.lock();
            (st.expect_hidden && !st.fell_back && st.current.is_none()).then(|| st.pids.clone())
        };
        pids.map(|p| watch::main_candidates(&p).into_iter().filter(|(_, visible)| !visible).map(|(h, _)| h).collect())
            .unwrap_or_default()
    };
    let (todo, wins, rescue) = {
        let mut st = s.lock();
        if st.fell_back || st.pids.is_empty() {
            return false;
        }
        st.fell_back = true;
        let current = st.current;
        // Lancement cache : le jeu n'affichera jamais sa fenetre lui-meme. Tant que LA fenetre du jeu n'est pas connue, toute
        // candidate principale est donc rendue VISIBLE (hors de ce mode, une fenetre pas encore affichee reste cachee : le jeu
        // s'en charge). Jamais de jeu invisible.
        let hidden = st.expect_hidden;
        let is_main = |win: isize, o: &Origin| {
            current == Some(win)
                || (hidden
                    && current.is_none()
                    && guard::main_sized(o.rect.2, o.rect.3)
                    && unsafe { IsWindow(hw(win)) } != 0)
        };
        let mut wins: Vec<Returned> =
            st.origin.drain().map(|(win, origin)| Returned { win, origin, main: is_main(win, &origin) }).collect();
        if hidden && current.is_none() {
            for h in unseen {
                if !wins.iter().any(|r| r.win == h) {
                    wins.push(Returned { win: h, origin: unsafe { Origin::of(hw(h)) }, main: true });
                }
            }
        }
        // ... et s'il n'y a aucune fenetre principale a rendre (pas encore creee, ou jamais vue faute de hooks), on la guette
        let rescue = (hidden && !wins.iter().any(|r| r.main)).then(|| (st.pids.clone(), st.gen));
        wins.sort_by_key(|r| r.main); // LA fenetre du jeu en dernier : elle finit au-dessus des autres
        st.released = match current {
            Some(c) => vec![c],
            None => wins.iter().map(|r| r.win).collect(),
        };
        // le jeu n'est plus dans la Scene : meme chemin qu'un retour au launcher, sauf que sa fenetre lui est rendue (plus bas)
        let todo = dispatch(&mut st, Event::Leave);
        if todo.shows_curtain() {
            st.title.clear();
            st.caption = CAPTION_TO_LAUNCHER.to_string();
        }
        (todo, wins, rescue)
    };
    s.log(format!("repli decide ({}) : {detail}", reason.as_str()));
    run(s, &todo); // retire les hooks (`Detach`), referme puis rouvre le rideau sur le launcher
    game_window::release(s, wins, reason, detail);
    if let Some((pids, gen)) = rescue {
        s.log(
            "lancement cache : aucune fenetre de jeu a rendre pour l'instant, elle sera montree des qu'elle existera",
        );
        watch::rescue_hidden(pids, gen);
    }
    true
}

/// Lancement cache : la candidate principale ADOPTEE, restee cachee et seule depuis `guard::HIDDEN_SETTLE`, devient LA fenetre du
/// jeu sans evenement d'affichage (il n'y en aura pas). Sa pose l'affichera. Si le jeu l'affiche quand meme lui-meme, le chemin
/// normal l'a deja reconnue (`current`) et ceci ne fait rien : jamais de double traitement. Lectures locales.
fn promote_hidden(st: &mut State, parent: isize, now: Instant) -> Option<isize> {
    if !st.expect_hidden || st.current.is_some() {
        return None;
    }
    // candidates principales encore en vie, adoptees ou non : s'il y en a plusieurs, on ne choisit pas (le delai de garde
    // « aucune fenetre » finira par les rendre toutes, visibles)
    let mut mains = st
        .origin
        .iter()
        .filter(|(w, o)| guard::main_sized(o.rect.2, o.rect.3) && unsafe { IsWindow(hw(**w)) } != 0)
        .map(|(w, _)| *w);
    let (win, None) = (mains.next()?, mains.next()) else { return None };
    let settled = st.adopted_at.get(&win).is_some_and(|t| now.saturating_duration_since(*t) >= guard::HIDDEN_SETTLE);
    let ready = settled && unsafe { GetWindow(hw(win), GW_OWNER) as isize == parent && IsWindowVisible(hw(win)) == 0 };
    if !ready {
        return None;
    }
    mark_shown(st, win);
    Some(win)
}

/// Gardes du lancement en cours, a chaque battement du rideau (fil de l'interface) : relance le rattachement s'il a ete refuse,
/// declenche le repli quand `crate::guard::verdict` le dit. Lectures locales seulement.
pub(super) fn guard_tick(s: &Shared) {
    let (verdict, retry, detail, promoted) = {
        let mut st = s.lock();
        if st.fell_back || st.pids.is_empty() {
            return;
        }
        let now = Instant::now();
        let promoted = promote_hidden(&mut st, s.parent, now);
        // Ne restent que les refus qui comptent : fenetre toujours la, et qui est (ou peut encore etre) LA fenetre du jeu. Des que
        // celle-ci est connue, les refus des autres fenetres sont oublies : ils ne declenchent plus jamais de repli.
        let current = st.current;
        st.refused.retain(|w, _| unsafe { IsWindow(hw(*w)) } != 0 && (current.is_none() || current == Some(*w)));
        // Seule une fenetre que le jeu a AFFICHEE peut faire conclure a un echec (c'est elle que le joueur attend, garee hors
        // ecran) ; une fenetre cachee refusee est seulement retentee. La plus avancee vers le repli decide.
        let refused = st
            .refused
            .iter()
            .filter(|(w, _)| unsafe { IsWindowVisible(hw(**w)) } != 0 || (st.expect_hidden && st.origin.get(*w).is_some_and(|o| guard::main_sized(o.rect.2, o.rect.3))))
            .map(|(_, r)| (now.saturating_duration_since(r.since), r.attempts))
            .max_by_key(|(since, attempts)| (*attempts >= guard::ADOPTION_MIN_ATTEMPTS, *since));
        let watched = Watched {
            active: true,
            since_watch: st.started.map(|t| now.saturating_duration_since(t)),
            window_shown: current.is_some(),
            refused,
        };
        let verdict = guard::verdict(&st.guards, &watched);
        let detail = match verdict {
            Some(FallbackReason::AdoptionFailed) => {
                let (since, attempts) = watched.refused.unwrap_or_default();
                format!(
                    "fenetre du jeu toujours pas possedee par le launcher apres {attempts} tentatives en {} s",
                    since.as_secs()
                )
            }
            Some(_) => format!(
                "aucune fenetre de jeu affichee {} s apres le lancement",
                watched.since_watch.unwrap_or_default().as_secs()
            ),
            None => String::new(),
        };
        // une tentative a la fois (les corrections en file sont fusionnees) : la fenetre qui attend depuis le plus longtemps
        let retry = if verdict.is_none() {
            st.refused
                .iter_mut()
                .filter(|(_, r)| now.saturating_duration_since(r.asked) >= ADOPTION_RETRY)
                .min_by_key(|(_, r)| r.asked)
                .map(|(w, r)| {
                    r.asked = now;
                    *w
                })
        } else {
            None
        };
        (verdict, retry, detail, promoted)
    };
    if let Some(win) = promoted {
        s.log(format!("lancement cache : fenetre du jeu ({}) tenue pour affichee (le jeu ne la montrera pas, l'hote le fera a la pose)", unsafe { util::class_name(hw(win)) }));
        game_window::announce(s, win);
    }
    if let Some(win) = retry {
        game_window::request_fix(s, win, s.parent, None);
    }
    if let Some(reason) = verdict {
        fallback(s, reason, detail);
    }
}
