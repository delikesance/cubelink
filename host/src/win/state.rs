//! État partagé de la Scène Windows.

use super::debug::dbg;
use super::game_window;
use super::game_window::Origin;
use super::util::hw;
use crate::health::HostEvent;
use crate::observer::ObserverSlot;
use crate::scene::Common;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;
use windows_sys::Win32::Foundation::HWND;

/// Rattachement refuse : une fenetre n'est pas possedee par celle du launcher apres une tentative terminee.
#[derive(Clone, Copy, Debug)]
pub(super) struct Refused {
    /// Premier refus constate.
    pub(super) since: Instant,
    /// Tentatives terminees sur un refus.
    pub(super) attempts: u32,
    /// Derniere nouvelle tentative demandee.
    pub(super) asked: Instant,
}

/// Fenetre du jeu visible a l'ecran alors qu'elle n'est pas rattachee (le jeu l'a affichee et ne repond pas).
#[derive(Clone, Copy, Debug)]
pub(super) struct Exposed {
    pub(super) since: Instant,
    /// Deja signalee au journal permanent (une ligne par fenetre).
    pub(super) logged: bool,
}

#[derive(Default)]
pub struct State {
    /// Part commune aux deux systemes (voir `crate::scene`), accessible directement par `Deref`.
    pub(super) c: Common<isize>,
    /// Fenetres en cours d'adoption (evite les doublons entre les evenements et le balayage lent).
    pub(super) adopting: HashSet<isize>,
    /// Toute fenetre du jeu qu'on a touchee (garee, adoptee), telle qu'elle etait avant : de quoi la rendre. Une fenetre absente
    /// d'ici n'est plus (ou pas) a nous : le fil de la fenetre du jeu ignore les commandes qui la visent.
    pub(super) origin: HashMap<isize, Origin>,
    /// (largeur, hauteur, bande) de la decoupe actuellement appliquee a la fenetre du jeu ; (0, 0, 0) : aucune. Bande 0 : region
    /// pleine (le jeu en porte toujours une une fois pose, voir `game_window::apply_region`).
    pub(super) region: (i32, i32, i32),
    /// Fenetres dont le rattachement est refuse, tant qu'elles peuvent etre LA fenetre du jeu (`current` inconnue, ou elle-meme).
    pub(super) refused: HashMap<isize, Refused>,
    /// Fenetres secondaires non rattachees deja signalees au journal (une ligne par fenetre).
    pub(super) shrugged: HashSet<isize>,
    /// Fenetres que le jeu a AFFICHEES avant la fin de leur adoption (voir `embedded::adopt`).
    pub(super) shown_early: HashSet<isize>,
    /// Fenetres constatees visibles a l'ecran sans etre rattachees (voir `embedded::cover_exposed`).
    pub(super) exposed: HashMap<isize, Exposed>,
    /// Dernier changement de `fullscreen` (voir `embedded::note_fullscreen`).
    pub(super) fullscreen_at: Option<Instant>,
    /// Le focus est a rendre au jeu apres la bascule plein ecran du launcher (voir `embedded::refocus`).
    pub(super) refocus: bool,
}

impl std::ops::Deref for State {
    type Target = Common<isize>;
    fn deref(&self) -> &Common<isize> {
        &self.c
    }
}

impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Common<isize> {
        &mut self.c
    }
}

pub struct Shared {
    /// Zone de jeu : cible des messages de l'API.
    pub(super) host: AtomicIsize,
    pub(super) curtain: AtomicIsize,
    /// Fenetre du launcher.
    pub(super) parent: isize,
    pub(super) state: Mutex<State>,
    /// Observateur de l'appelant. Verrou distinct de l'etat : il n'est tenu que le temps de cloner le pointeur.
    pub(super) observer: ObserverSlot,
    /// File du fil des appels synchrones vers la fenetre du jeu.
    pub(super) game: mpsc::Sender<game_window::Cmd>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Etat partage, s'il existe : les procedures de fenetre et les hooks ne paniquent jamais (un panic y arreterait le processus).
pub(super) fn shared() -> Option<&'static Arc<Shared>> {
    SHARED.get()
}

impl Shared {
    /// Cree l'etat partage (un seul hote par processus) et demarre le fil de la fenetre du jeu.
    pub(super) fn install(parent: isize) -> Result<Arc<Shared>, String> {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            host: AtomicIsize::new(0),
            curtain: AtomicIsize::new(0),
            parent,
            state: Mutex::new(State::default()),
            observer: ObserverSlot::default(),
            game: tx,
        });
        SHARED.set(shared.clone()).map_err(|_| "hote deja demarre")?;
        game_window::spawn(rx)?;
        Ok(shared)
    }

    /// Verrou d'etat, tolerant a l'empoisonnement (l'etat reste coherent : chaque operation le met a jour d'un bloc).
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn host(&self) -> HWND {
        hw(self.host.load(Ordering::SeqCst))
    }

    pub(super) fn curtain(&self) -> HWND {
        hw(self.curtain.load(Ordering::SeqCst))
    }

    /// Annonce `ev` a l'observateur. JAMAIS sous le verrou d'etat : l'observateur est du code de l'appelant.
    pub(super) fn emit(&self, ev: HostEvent) {
        self.observer.emit(&ev);
    }

    /// Etape cle : journal permanent (observateur) et, avec `CUBELINK_STAGE_DEBUG`, dans le fil horodate du diagnostic.
    pub(super) fn log(&self, m: impl Into<String>) {
        let m = m.into();
        dbg(&m);
        self.emit(HostEvent::Log(m));
    }
}
