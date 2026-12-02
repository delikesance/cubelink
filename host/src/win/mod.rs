//! Implementation Win32 de la Scene (voir la doc du crate).
//!
//! Couche MINCE : elle traduit ce qui se passe en [`Event`], les passe a la machine [`crate::flow`] sous le verrou d'etat, puis
//! execute les [`Effect`] rendus une fois le verrou relache.
//!
//! * `mod.rs`            : `Backend` de la Scene commune (`crate::scene`, ou vit l'API publique), etat propre a Windows, execution des effets, repli.
//! * `embedded.rs`       : zone de jeu et rideau dans la fenetre du launcher ; adoption et calage de la fenetre du jeu.
//! * `game_window.rs`    : fil unique des appels synchrones vers la fenetre du jeu (adoption, styles, decoupe, restitution).
//! * `watch.rs`          : surveillance des fenetres du processus de jeu (hooks WinEvent, balayage de secours).
//! * `curtain_window.rs` : contenu, rendu et minuteur du rideau.
//! * `debug.rs`, `util.rs` : journal de diagnostic et mesures ; petits outils Win32.
//!
//! Verrou d'etat : pris UNE fois par operation, jamais tenu pendant un appel Win32 qui peut attendre un autre fil, ni pendant un
//! appel a l'observateur ([`crate::health`]).
//!
//! Repli : quand la Scene ne peut pas tenir le jeu (hooks refuses, rattachement refuse, aucune fenetre dans le delai de garde, ou
//! demande de l'appelant), `fallback` rend sa fenetre au jeu, rouvre le rideau sur le launcher et annonce
//! [`HostEvent::Fallback`]. Le jeu n'est jamais tue et ne reste jamais invisible.

mod backend;
mod curtain_window;
mod debug;
mod effects;
mod embedded;
mod game_window;
mod state;
mod supervise;
mod util;
mod watch;

use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub use backend::GameHost;
use effects::{dispatch, run_if, Todo};
pub use state::Shared;
use state::{shared, Exposed, Refused};
use supervise::{fallback, guard_tick, mark_shown, on_reveal};

/// Le rideau doit etre affiche / remonte et anime (envoye a la zone de jeu, execute sur le fil de l'interface).
const WM_APP_CURTAIN_ON: u32 = WM_APP + 2;
/// Ouvrir le rideau (`wparam` = 1 : la fermeture de l'ancien jeu est abandonnee).
const WM_APP_REVEAL: u32 = WM_APP + 3;
/// Recaler le jeu / le rideau (poste par les evenements Windows, execute sur le fil de l'interface).
const WM_APP_SYNC: u32 = WM_APP + 5;
/// Une fenetre du jeu vient d'apparaitre (lparam = son HWND) : le rideau remonte juste au-dessus d'elle.
const WM_APP_RAISE: u32 = WM_APP + 6;
/// Fil de surveillance : (re)pose les hooks sur le processus `wparam` (0 = les retire).
const WM_APP_HOOK: u32 = WM_APP + 7;
