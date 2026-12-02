//! La zone de jeu vit dans la fenetre du launcher.
//!
//! La fenetre du jeu est REPARENTEE dans la « scene », une sous-fenetre du launcher (toujours au-dessus de ses autres enfants) :
//! elle n'a plus ni cadre ni bouton de barre des taches (le gestionnaire de fenetres ne la gere plus), suit la scene au pixel pres,
//! et peut recevoir le focus clavier (`XSetInputFocus`). Le panneau « en jeu » reduit la scene : le jeu garde sa taille, rognee.
//! Le rideau est une fenetre ARGB `override-redirect` au-dessus de tout, calee sur la zone, traversee par la souris.
//!
//! Repli si le reparentage est refuse (et d'office des qu'un gestionnaire de fenetres tourne) : `WM_TRANSIENT_FOR` = launcher,
//! `_MOTIF_WM_HINTS` sans decoration, `SKIP_TASKBAR`, calage en coordonnees ecran, garage hors ecran, panneau decoupe par XShape.
//! Verifie par `tests/x11_transient_adopt.rs` (gestionnaire simule par `_NET_SUPPORTING_WM_CHECK`) et `tests/x11_transient_openbox.rs`
//! (vrai gestionnaire, `openbox`) ; pas sous Mutter, KWin ni XWayland.

mod adopt;
mod curtain;
mod fullscreen;
mod release;
mod stage;
mod sync;
mod window;

pub(super) use adopt::{adopt, announce, keep_undecorated, retry, shown};
#[cfg(test)]
use adopt::{motif_needs_reset, MOTIF_UNDECORATED};
pub(super) use curtain::{curtain_off, curtain_on, keep_curtain_on_top};
pub(super) use fullscreen::{end_fullscreen, net_wm_state_request};
pub(super) use release::{release, reparented_away};
pub(super) use stage::{foreground, hide_game, refocus, settle_pose, show_game, unstage};
pub(super) use sync::{game_moved, sync};
pub(super) use window::{create, Origin, Returned};

#[cfg(test)]
mod tests;
