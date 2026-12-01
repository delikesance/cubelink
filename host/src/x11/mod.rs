//! Implementation X11 de la Scene (Linux : X11 ou XWayland ; voir la doc du crate).
//!
//! Meme role et meme API que `win` : une couche MINCE qui traduit ce qui se passe en [`Event`], les passe a la machine
//! [`crate::flow`] sous le verrou d'etat, puis execute les [`Effect`] rendus une fois le verrou relache.
//!
//! Difference de fond : sous X11 la fenetre du jeu est REPARENTEE (`XReparentWindow`) dans une sous-fenetre (« scene ») du
//! launcher. Une fille X11 peut avoir le focus clavier (`XSetInputFocus`), et le gestionnaire de fenetres ne la voit plus : pas de
//! cadre, pas de bouton dans la barre des taches, calage exact. Le panneau « en jeu » reduit la scene (le jeu garde sa taille,
//! rogne) ; le rideau est une fenetre ARGB `override-redirect`, traversee par la souris. Repli si le reparentage est refuse :
//! `WM_TRANSIENT_FOR` + `_MOTIF_WM_HINTS` sans decoration + `SKIP_TASKBAR`.
//!
//! * `mod.rs`            : `Backend` de la Scene commune (`crate::scene`, ou vit l'API publique), etat propre a X11, execution des effets, repli, gardes.
//! * `embedded.rs`       : scene et rideau (fenetres), adoption, calage, pose, plein ecran, restitution au bureau.
//! * `watch.rs`          : fil des evenements X11 (detection des fenetres du jeu), balayage de secours.
//! * `curtain_window.rs` : contenu, rendu et minuteur du rideau.
//! * `util.rs`           : atomes, lectures de proprietes.
//!
//! Verrou d'etat : pris UNE fois par operation, jamais tenu pendant un appel a l'observateur ([`crate::health`]). Les requetes X
//! passent par UNE connexion partagee (`RustConnection` est `Send + Sync`) : un fil attend les evenements, un autre bat la cadence
//! du rideau, les appels de l'API partent de leur propre fil. Toute erreur X sur une fenetre disparue est ignoree.
//!
//! Repli : quand la Scene ne peut pas tenir le jeu (rattachement refuse, aucune fenetre dans le delai de garde, ou demande de
//! l'appelant), `fallback` rend sa fenetre au jeu, rouvre le rideau sur le launcher et annonce [`HostEvent::Fallback`]. Le jeu
//! n'est jamais tue et ne reste jamais invisible.

mod backend;
mod curtain_window;
mod effects;
mod embedded;
mod state;
mod supervise;
mod util;
mod watch;

use std::sync::OnceLock;
use std::time::Instant;

pub use backend::GameHost;
#[cfg(test)]
use backend::{initial_scale, sanitize_scale};
use effects::{dispatch, run_if};
use state::Refused;
pub use state::Shared;
use supervise::{guard_tick, mark_shown};

/// Journal de diagnostic (`CUBELINK_STAGE_DEBUG`) : stderr, horodate.
fn dbg_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CUBELINK_STAGE_DEBUG").is_some())
}

fn dbg(m: &str) {
    if dbg_on() {
        static T0: OnceLock<Instant> = OnceLock::new();
        eprintln!("[scene x11 +{:>7} ms] {m}", T0.get_or_init(Instant::now).elapsed().as_millis());
    }
}

#[cfg(test)]
mod tests;
