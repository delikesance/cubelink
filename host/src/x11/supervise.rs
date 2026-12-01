//! Surveillance du jeu : apparition, révélation, repli et battement de garde.

use super::dbg;
use super::effects::{dispatch, run};
use super::state::{Shared, State};
use super::{embedded, util};
use crate::flow::{Event, CAPTION_TO_LAUNCHER};
use crate::guard::{self, Watched, ADOPTION_RETRY};
use crate::health::FallbackReason;
use std::time::{Duration, Instant};

/// LA fenetre du jeu vient d'apparaitre (affichee par le jeu apres son adoption, ou deja visible a l'adoption).
pub(super) fn mark_shown(st: &mut State, win: u32) {
    st.current = Some(win);
    st.shown_at = Some(Instant::now());
    if let Some(t) = st.tracker.as_mut() {
        t.window_shown();
    }
    dispatch(st, Event::WindowShown); // aucun effet : la pose se fait au battement suivant
}

/// Ouverture du rideau demandee.
pub(super) fn on_reveal(s: &Shared, cancel: bool) {
    let pending = !cancel && s.lock().pose_pending;
    if pending {
        // ouverture demandee pendant l'attente de la premiere pose : on pose tout de suite (le rideau ne s'ouvre pas sur du vide)
        embedded::settle_pose(s, true);
    }
    let todo = {
        let mut st = s.lock();
        if cancel {
            st.close_asked = false; // le jeu ne s'est pas ferme : il reste dans la Scene, corrections comprises
        }
        dbg(&format!(
            "ouverture demandee : vue={:?} adoptees={} courante={:?}",
            st.machine.view(),
            st.adopted.len(),
            st.current
        ));
        dispatch(&mut st, if cancel { Event::CancelClose } else { Event::Reveal })
    };
    run(s, &todo);
}

/// REPLI : la Scene renonce pour le lancement en cours. Toute fenetre du jeu deja touchee lui est rendue, la surveillance
/// s'arrete, le rideau se rouvre sur le launcher, puis `HostEvent::Fallback` est emis, une seule fois (apres la restitution : a
/// l'instant de l'evenement, la fenetre EST rendue). Faux (sans effet) s'il n'y a pas de jeu surveille ou si le repli a deja eu lieu.
pub(super) fn fallback(s: &Shared, reason: FallbackReason, detail: String) -> bool {
    let (todo, wins) = {
        let mut st = s.lock();
        if st.fell_back || st.pids.is_empty() {
            return false;
        }
        st.fell_back = true;
        let current = st.current;
        // Lancement cache : tant que LA fenetre du jeu n'est pas connue, toute candidate principale est rendue VISIBLE (hors de ce
        // mode, une fenetre pas encore affichee reste cachee : le jeu s'en charge). Jamais de jeu invisible.
        let hidden = st.expect_hidden;
        let mut wins: Vec<embedded::Returned> = st
            .origin
            .drain()
            .map(|(win, origin)| embedded::Returned {
                win,
                origin,
                main: current == Some(win)
                    || (hidden && current.is_none() && guard::main_sized(origin.rect.2, origin.rect.3)),
            })
            .collect();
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
        (todo, wins)
    };
    s.log(format!("repli decide ({}) : {detail}", reason.as_str()));
    // la fenetre est rendue AVANT que le rideau ne se rouvre : le joueur ne voit jamais la scene vide
    embedded::release(s, wins, reason, detail);
    run(s, &todo);
    true
}

/// Lancement cache : la candidate principale ADOPTEE, restee cachee et seule depuis `guard::HIDDEN_SETTLE`, devient LA fenetre du
/// jeu sans evenement d'affichage (il n'y en aura pas). Sa pose l'affichera.
fn promote_hidden(s: &Shared, now: Instant) -> Option<u32> {
    let win = {
        let st = s.lock();
        if !st.expect_hidden || st.current.is_some() {
            return None;
        }
        let mut mains = st.origin.iter().filter(|(_, o)| guard::main_sized(o.rect.2, o.rect.3)).map(|(w, _)| *w);
        let (win, None) = (mains.next()?, mains.next()) else { return None };
        let settled =
            st.adopted_at.get(&win).is_some_and(|t| now.saturating_duration_since(*t) >= guard::HIDDEN_SETTLE);
        if !settled {
            return None;
        }
        win
    };
    let ready =
        util::exists(&s.conn, win) && !util::is_mapped(&s.conn, win) && util::parent_of(&s.conn, win) == Some(s.stage);
    if !ready {
        return None;
    }
    let mut st = s.lock();
    if st.current.is_some() || !st.origin.contains_key(&win) {
        return None;
    }
    mark_shown(&mut st, win);
    Some(win)
}

/// Gardes du lancement en cours, a chaque battement du rideau : relance le rattachement s'il a ete refuse, declenche le repli
/// quand `crate::guard::verdict` le dit.
pub(super) fn guard_tick(s: &Shared) {
    {
        let st = s.lock();
        if st.fell_back || st.pids.is_empty() {
            return;
        }
    }
    let now = Instant::now();
    let promoted = promote_hidden(s, now);
    // refus a oublier : fenetre disparue, ou tenue dans la scene depuis assez longtemps
    let gone: Vec<u32> = {
        let st = s.lock();
        let held = |w: &u32, bad_at: Instant| {
            now.saturating_duration_since(bad_at) >= Duration::from_secs(1)
                && util::parent_of(&s.conn, *w) == Some(s.stage)
        };
        st.refused.iter().filter(|(w, r)| !util::exists(&s.conn, **w) || held(w, r.bad_at)).map(|(w, _)| *w).collect()
    };
    let (verdict, retry, detail) = {
        let mut st = s.lock();
        // Ne restent que les refus qui comptent : fenetre toujours la, et qui est (ou peut encore etre) LA fenetre du jeu.
        let current = st.current;
        st.refused.retain(|w, _| !gone.contains(w) && (current.is_none() || current == Some(*w)));
        let refused = st
            .refused
            .values()
            .map(|r| (now.saturating_duration_since(r.since), r.attempts))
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
                    "fenetre du jeu toujours pas dans la scene du launcher apres {attempts} tentatives en {} s",
                    since.as_secs()
                )
            }
            Some(_) => format!(
                "aucune fenetre de jeu affichee {} s apres le lancement",
                watched.since_watch.unwrap_or_default().as_secs()
            ),
            None => String::new(),
        };
        // une tentative a la fois : la fenetre qui attend depuis le plus longtemps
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
        (verdict, retry, detail)
    };
    if let Some(win) = promoted {
        s.log(format!("lancement cache : fenetre du jeu ({}) tenue pour affichee (le jeu ne la montrera pas, l'hote le fera a la pose)", util::class_name(&s.conn, win)));
        embedded::announce(s, win);
    }
    if let Some(win) = retry {
        embedded::retry(s, win);
    }
    if let Some(reason) = verdict {
        fallback(s, reason, detail);
    }
}
