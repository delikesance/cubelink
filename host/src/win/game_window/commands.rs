//! Commandes du fil du jeu et files de coalescence.

use super::origin::Returned;
use crate::health::FallbackReason;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

pub(crate) enum Cmd {
    /// Rattacher une fenetre du jeu qui vient d'etre detectee.
    Adopt(isize),
    /// Remettre style, proprietaire et style etendu ; `region` : (largeur, hauteur, bande) de la decoupe a appliquer.
    Fix { win: isize, parent: isize, region: Option<(i32, i32, i32)> },
    /// Rendre a ces fenetres toute leur surface (panneau « en jeu » ferme).
    ClearRegion(Vec<isize>),
    /// Afficher la fenetre du jeu sur `rect` (ecran), juste sous `after` (le rideau).
    Show { win: isize, after: isize, rect: (i32, i32, i32, i32) },
    /// Cacher la fenetre du jeu.
    Hide(isize),
    /// Appliquer le dernier calage demande (`PLACE`).
    Place,
    /// Donner le premier plan a cette fenetre (celle du jeu, ou celle du launcher quand le jeu est cache).
    Foreground(isize),
    /// Repli : rendre ces fenetres au jeu, puis annoncer `HostEvent::Fallback`.
    Release { wins: Vec<Returned>, reason: FallbackReason, detail: String },
    /// Verifier que les fenetres rendues le sont restees ; les rendre a nouveau sinon.
    Reassert(Vec<Returned>),
    /// Lancement cache, hors Scene : montrer cette fenetre du jeu, que personne d'autre n'affichera (lancement `gen`).
    Rescue { win: isize, gen: u64 },
}

/// Une correction est en file ou en cours : les suivantes sont inutiles (la prochaine synchronisation refait le constat).
pub(super) static FIX_QUEUED: AtomicBool = AtomicBool::new(false);

/// Dernier calage demande, pas encore applique : seul le plus recent compte (le jeu en chargement n'en traite que ~12 par seconde).
#[derive(Default)]
pub(super) struct Placement {
    /// Fenetre a deplacer et rectangle ecran voulu.
    pub(super) rect: Option<(isize, (i32, i32, i32, i32))>,
    /// Fenetre a remettre juste sous `after` (le rideau).
    pub(super) below: Option<(isize, isize)>,
}

pub(super) static PLACE: Mutex<Placement> = Mutex::new(Placement { rect: None, below: None });

pub(super) static PLACE_QUEUED: AtomicBool = AtomicBool::new(false);
