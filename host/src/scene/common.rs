//! Part commune de l'état, identique sous Windows et X11.

use crate::flow::Machine;
use crate::guard::Guards;
use crate::progress::{Closer, Tracker};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::time::Instant;

/// Etat du lancement commun aux deux systemes (une fenetre est un `W` : HWND sous Windows, XID sous X11).
pub struct Common<W> {
    /// Deroulement de la vue (rideau, pose de la fenetre du jeu, panneau).
    pub(crate) machine: Machine,
    pub(crate) pids: HashSet<u32>,
    pub(crate) adopted: Vec<W>,
    /// LA fenetre du jeu (adoptee puis affichee par le jeu).
    pub(crate) current: Option<W>,
    pub(crate) shown_at: Option<Instant>,
    pub(crate) title: String,
    pub(crate) caption: String,
    pub(crate) tracker: Option<Tracker>,
    pub(crate) closer: Option<Closer>,
    /// Apparition du rideau (horloge de ses animations).
    pub(crate) curtain_t0: Option<Instant>,
    /// Zone de jeu en coordonnees client de la fenetre du launcher (x, y, largeur, hauteur).
    pub(crate) view: (i32, i32, i32, i32),
    /// Debut de la surveillance du jeu courant (`watch`).
    pub(crate) started: Option<Instant>,
    /// La Scene a renonce pour ce lancement (repli) ; remis a faux par `begin`.
    pub(crate) fell_back: bool,
    /// `HostEvent::Adopted` deja emis pour le jeu surveille.
    pub(crate) announced: bool,
    /// Lancement CACHE (`GameHost::expect_hidden`) : le jeu n'affichera pas sa fenetre lui-meme ; c'est l'hote qui la montre, a la
    /// pose ou, quoi qu'il arrive, en la lui rendant. Vaut pour le lancement en cours ; remis a faux par `begin`.
    pub(crate) expect_hidden: bool,
    /// La premiere pose de LA fenetre du jeu attend (`guard::pose_waits`) : elle reste garee, rien ne la cale.
    pub(crate) pose_pending: bool,
    /// Dernier cadre remis par le jeu sur une fenetre pas encore posee.
    pub(crate) reframed_at: Option<Instant>,
    /// Instant ou chaque fenetre adoptee l'a ete.
    pub(crate) adopted_at: HashMap<W, Instant>,
    /// Numero du lancement surveille (change a chaque `watch` et a chaque fin de jeu) : ce qui a ete mis en route pour un
    /// lancement (guet d'une fenetre cachee) s'arrete quand il n'est plus le courant.
    pub(crate) gen: u64,
    /// `request_close` a ete demande au jeu surveille : sa fenetre se defait, on ne la corrige plus.
    pub(crate) close_asked: bool,
    /// Fenetres rendues au jeu par le dernier repli : `request_close` peut encore leur demander de se fermer.
    pub(crate) released: Vec<W>,
    /// LA fenetre du jeu occupe l'ecran (derniere valeur annoncee par `HostEvent::Fullscreen`).
    pub(crate) fullscreen: bool,
    pub(crate) guards: Guards,
    /// Corps (sans horodatage) de la derniere ligne du jeu : un bruit repete ne compte pas pour la quietude (`is_noise`).
    pub(crate) last_body: Option<String>,
    /// Lignes ecartees comme bruit depuis le debut de la surveillance (journalisees a l'ouverture forcee).
    pub(crate) noise_lines: u64,
    /// L'ouverture forcee par le maximum de `is_ready` a deja ete journalisee pour ce lancement.
    pub(crate) forced_logged: bool,
}

impl<W> Default for Common<W> {
    fn default() -> Self {
        Self {
            machine: Machine::default(),
            pids: HashSet::new(),
            adopted: Vec::new(),
            current: None,
            shown_at: None,
            title: String::new(),
            caption: String::new(),
            tracker: None,
            closer: None,
            curtain_t0: None,
            view: (0, 0, 0, 0),
            started: None,
            fell_back: false,
            announced: false,
            expect_hidden: false,
            pose_pending: false,
            reframed_at: None,
            adopted_at: HashMap::new(),
            gen: 0,
            close_asked: false,
            released: Vec::new(),
            fullscreen: false,
            guards: Guards::default(),
            last_body: None,
            noise_lines: 0,
            forced_logged: false,
        }
    }
}

impl<W: Copy + Eq + Hash> Common<W> {
    /// Remise a zero de la part commune pour un nouveau jeu surveille (`watch`).
    pub(super) fn reset_for_watch(&mut self, pid: u32) {
        self.pids.clear();
        self.pids.insert(pid);
        self.adopted.clear();
        self.released.clear();
        self.current = None;
        self.shown_at = None;
        self.adopted_at.clear();
        self.pose_pending = false;
        self.reframed_at = None;
        self.close_asked = false;
        self.announced = false;
        self.last_body = None;
        self.noise_lines = 0;
        self.forced_logged = false;
        self.gen += 1;
        self.started = Some(Instant::now());
    }

    /// Fenetres a qui demander la fermeture : LA fenetre du jeu seulement (les fenetres d'aide adoptees n'ont pas a la recevoir) ;
    /// a defaut (pas encore affichee), toutes les fenetres adoptees ; apres un repli, celles qu'on a rendues au jeu.
    pub(crate) fn close_targets(&self) -> Vec<W> {
        match self.current {
            Some(c) => vec![c],
            None if !self.adopted.is_empty() => self.adopted.clone(),
            None => self.released.clone(),
        }
    }
}
