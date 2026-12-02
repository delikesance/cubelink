//! État partagé de la Scène X11.

use super::backend::initial_scale;
use super::dbg;
use super::embedded::Origin;
use super::util::Atoms;
use super::{curtain_window, embedded, util, watch};
use crate::flow::Cadence;
use crate::health::HostEvent;
use crate::observer::ObserverSlot;
use crate::scene::Common;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use x11rb::connection::Connection;
use x11rb::rust_connection::RustConnection;

/// Rattachement refuse : une fenetre n'est pas dans la scene apres une tentative terminee.
#[derive(Clone, Copy, Debug)]
pub(super) struct Refused {
    /// Premier refus constate.
    pub(super) since: Instant,
    /// Tentatives terminees sur un refus.
    pub(super) attempts: u32,
    /// Derniere nouvelle tentative demandee.
    pub(super) asked: Instant,
    /// Dernier constat de refus : la fenetre reste « refusee » tant qu'elle n'a pas tenu un moment dans la scene (le jeu defait le
    /// rattachement de facon asynchrone, une tentative qui « reussit » n'est qu'un repit).
    pub(super) bad_at: Instant,
}

#[derive(Default)]
pub struct State {
    /// Part commune aux deux systemes (voir `crate::scene`), accessible directement par `Deref`.
    pub(super) c: Common<u32>,
    /// Toute fenetre du jeu qu'on a touchee, telle qu'elle etait avant : de quoi la rendre.
    pub(super) origin: HashMap<u32, Origin>,
    /// Fenetres dont le rattachement est refuse, tant qu'elles peuvent etre LA fenetre du jeu.
    pub(super) refused: HashMap<u32, Refused>,
    /// C'est NOUS qui avons mis la fenetre du launcher en plein ecran (`_NET_WM_STATE_FULLSCREEN`) : a nous de la rendre.
    pub(super) launcher_fs: bool,
    /// Le plein ecran vient d'un message `_NET_WM_STATE` : seul un message contraire (ou la fin du jeu) le quitte, pas une taille.
    pub(super) fullscreen_msg: bool,
    /// Fenetres du bureau presentes au debut de la surveillance : jamais prises pour le jeu sur leur seule classe.
    pub(super) known_before: HashSet<u32>,
    /// Rectangle ecran applique au rideau, a la scene (repere du launcher) et au jeu (largeur, hauteur dans la scene).
    pub(super) curtain_rect: Option<(i32, i32, i32, i32)>,
    pub(super) stage_rect: Option<(i32, i32, i32, i32)>,
    /// `(fenetre, x, y, largeur, hauteur)` deja appliques au jeu : en ecran pour le jeu transitoire, `(0, 0)` dans la scene.
    pub(super) game_rect: Option<(u32, i32, i32, i32, i32)>,
    pub(super) stage_mapped: bool,
    /// Dernier `ConfigureNotify` synthetique envoye au jeu (fenetre, rectangle absolu en coordonnees racine).
    pub(super) notified: Option<(u32, (i32, i32, i32, i32))>,
    /// Dernier journal « le jeu a deplace sa fenetre » (limite le bruit) et nombre de corrections depuis.
    pub(super) fight_logged: Option<Instant>,
    pub(super) fights: u32,
    /// Dernier balayage de secours.
    pub(super) scanned_at: Option<Instant>,
}

impl std::ops::Deref for State {
    type Target = Common<u32>;
    fn deref(&self) -> &Common<u32> {
        &self.c
    }
}

impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Common<u32> {
        &mut self.c
    }
}

pub struct Shared {
    pub(super) conn: RustConnection,
    pub(super) atoms: Atoms,
    pub(super) root: u32,
    /// Fenetre du launcher.
    pub(super) parent: u32,
    /// Scene : sous-fenetre du launcher qui porte la fenetre du jeu.
    pub(super) stage: u32,
    pub(super) curtain: u32,
    pub(super) gc: u32,
    /// Profondeur du rideau (32 : ARGB, sinon celle de la racine).
    pub(super) depth: u8,
    /// Un gestionnaire de fenetres tourne (lu a l'installation) : le focus et le premier plan ont alors un sens.
    pub(super) wm_present: bool,
    /// Echelle d'affichage du rideau (bits d'un `f32`) : `GDK_SCALE` au depart, puis celle du launcher (`set_scale`).
    pub(super) scale: AtomicU32,
    pub(super) state: Mutex<State>,
    /// Observateur de l'appelant. Verrou distinct de l'etat : il n'est tenu que le temps de cloner le pointeur.
    pub(super) observer: ObserverSlot,
    pub(super) render: Mutex<curtain_window::Render>,
    pub(super) curtain_mapped: AtomicBool,
    pub(super) tick: AtomicU8,
    pub(super) stop: AtomicBool,
    pub(super) ticker: Mutex<Option<std::thread::Thread>>,
}

impl Shared {
    /// Ouvre la connexion X11, cree la scene et le rideau, demarre les fils de l'hote.
    pub(super) fn install(parent: u32) -> Result<Arc<Shared>, String> {
        let (conn, n) = RustConnection::connect(None).map_err(|e| format!("X11 indisponible : {e}"))?;
        let atoms = Atoms::new(&conn).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
        let screen = conn.setup().roots[n].clone();
        if !util::exists(&conn, parent) {
            return Err(format!("fenetre du launcher {parent:#x} introuvable"));
        }
        let made = embedded::create(&conn, &atoms, &screen, parent)?;
        let scale = initial_scale(std::env::var("GDK_SCALE").ok().as_deref());
        let wm_present = util::has_wm(&conn, &atoms, screen.root);
        let s = Arc::new(Shared {
            conn,
            atoms,
            root: screen.root,
            parent,
            stage: made.stage,
            curtain: made.curtain,
            gc: made.gc,
            depth: made.depth,
            wm_present,
            scale: AtomicU32::new(scale.to_bits()),
            state: Mutex::new(State::default()),
            observer: ObserverSlot::default(),
            render: Mutex::new(curtain_window::Render::new()),
            curtain_mapped: AtomicBool::new(false),
            tick: AtomicU8::new(Cadence::Off as u8),
            stop: AtomicBool::new(false),
            ticker: Mutex::new(None),
        });
        watch::start(&s)?;
        curtain_window::start_ticker(&s)?;
        Ok(s)
    }

    /// Echelle d'affichage courante du rideau.
    pub(super) fn scale(&self) -> f32 {
        f32::from_bits(self.scale.load(Ordering::Relaxed))
    }

    /// Verrou d'etat, tolerant a l'empoisonnement (l'etat reste coherent : chaque operation le met a jour d'un bloc).
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Annonce `ev` a l'observateur. JAMAIS sous le verrou d'etat : l'observateur est du code de l'appelant.
    pub(super) fn emit(&self, ev: HostEvent) {
        self.observer.emit(&ev);
    }

    /// Etape cle : journal permanent (observateur) et, avec `CUBELINK_STAGE_DEBUG`, sur stderr.
    pub(super) fn log(&self, m: impl Into<String>) {
        let m = m.into();
        dbg(&m);
        self.emit(HostEvent::Log(m));
    }

    pub(super) fn flush(&self) {
        let _ = self.conn.flush();
    }

    /// Fenetre a nous (scene, rideau) : jamais prise pour une fenetre de jeu.
    pub(super) fn own(&self, win: u32) -> bool {
        win == self.stage || win == self.curtain || win == self.parent
    }
}
