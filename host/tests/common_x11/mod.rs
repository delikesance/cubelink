//! Outils communs aux tests d'integration X11 de la Scene (`tests/x11_*.rs`).
//!
//! Chaque fichier de `tests/` est un processus a part avec UN test : il cree une fenetre « launcher » sur sa propre connexion X11,
//! y installe l'hote, lance un faux jeu (`src/bin/fake-game.rs`, variante X11) et verifie le resultat par des LECTURES X11
//! (parent, visibilite, rectangle ecran, focus). Aucune entree souris / clavier n'est envoyee ni simulee.
//!
//! Ces tests visent un serveur X11 NU (`xvfb-run`), sans gestionnaire de fenetres : sans lui, aucune decoration, aucun placement
//! ni reordonnancement ne vient fausser les lectures. Ils se mettent donc en retrait (le test passe, avec un message) quand
//! `DISPLAY` est absent OU quand un gestionnaire de fenetres tourne (`_NET_SUPPORTING_WM_CHECK`) : jamais de fenetre de test sur le
//! bureau de l'utilisateur, sauf `CUBELINK_X11_TESTS=1`.
//!
//! Le chemin TRANSITOIRE de l'hote (celui de tout bureau : `wm_present`) est exerce de deux facons, toutes deux lancees APRES
//! `available()` (l'hote lit `wm_present` une seule fois, a `GameHost::embed` : le gestionnaire doit donc exister avant) :
//!   - `FakeWmMark` : la seule propriete `_NET_SUPPORTING_WM_CHECK` de la racine. Deterministe, sans dependance : le serveur
//!     execute telles quelles les requetes de placement, les lectures sont exactes (`x11_transient_adopt`) ;
//!   - `RealWm` : un vrai gestionnaire leger (`openbox`), pour ce que la marque ne peut pas dire : cadre, contraintes de position,
//!     reprise du focus (`x11_transient_openbox`). Absent, le test se retire ; `CUBELINK_REQUIRE_WM=1` (CI) en fait un echec.
//!
//! Ce que ces tests NE peuvent PAS verifier : la barre des taches, la transparence du rideau (pas de compositeur), le comportement
//! de Mutter, de KDE ou de XWayland (openbox n'est pas Mutter), ni celui d'un vrai GLFW / SDL.

#![allow(dead_code)] // chaque scenario n'utilise qu'une partie des outils
#![allow(unused_imports)]

use std::sync::OnceLock;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

mod game;
mod launcher;
mod props;
mod reads;
mod sampling;
mod wm;

pub use game::{
    fullscreen_atom, game_grabs_screen, game_leaves_screen, game_sends_net_wm_state, net_wm_state, FakeGame,
};
pub use launcher::{pump_for, wait_until, Parent};
pub use props::{
    atom_named, bounding_shape, bounding_shaped, card1, card_prop, card_prop_typed, input_shape, input_shaped,
    move_window, prop32_any, two_monitors, window_under_pointer,
};
pub use reads::{
    assert_given_back, class_of, curtain, exists, focus, give_focus, mapped, on_screen, parent_of, rect, size, stage,
    visible, windows_of,
};
pub use wm::{available, FakeWm, FakeWmMark, RealWm};

static X: OnceLock<(RustConnection, u32)> = OnceLock::new();

/// Connexion X11 du test et fenetre racine.
pub fn x() -> &'static (RustConnection, u32) {
    X.get_or_init(|| {
        // Xvfb se reinitialise quand le dernier client part (fin d'un binaire de test) : la connexion qui suit peut etre
        // refusee un instant, on reessaie.
        let mut tries = 0;
        let (c, n) = loop {
            match RustConnection::connect(None) {
                Ok(ok) => break ok,
                Err(e) if tries < 40 => {
                    tries += 1;
                    let _ = e;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => panic!("connexion X11: {e:?}"),
            }
        };
        let root = c.setup().roots[n].root;
        (c, root)
    })
}

fn atom(name: &str) -> u32 {
    x().0.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom
}

#[path = "../shared/events.rs"]
mod events;
#[allow(unused_imports)] // chaque scenario n'utilise qu'une partie des outils
pub use events::Events;

#[path = "../shared/sampler.rs"]
mod sampler;
#[allow(unused_imports)]
pub use sampler::Sampler;
