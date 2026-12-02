//! Outils communs aux tests d'integration Win32 de la Scene.
//!
//! Chaque fichier de `tests/` est un processus a part (un seul hote par processus) avec UN test : il cree une fenetre « launcher »
//! sur son propre fil, y installe l'hote, lance un faux jeu (`src/bin/fake-game.rs`) et verifie le resultat par des LECTURES Win32
//! (proprietaire, styles, rectangle, visibilite). Aucune entree souris / clavier n'est envoyee ni simulee, nulle part.
//!
//! Ces tests ont besoin d'une session de bureau (creation de fenetres, hooks WinEvent) : poste de developpement ou runner CI
//! `windows-latest`. Ils n'ont PAS besoin du premier plan ni d'une fenetre active.

#![allow(dead_code)] // chaque scenario n'utilise qu'une partie des outils
#![allow(unused_imports)]

mod game;
mod launcher;
mod reads;
mod sampling;

pub use game::{game_grabs_screen, game_reframes, FakeGame};
pub use launcher::{pump, pump_for, wait_until, Parent};
pub use reads::{
    above, assert_given_back, class_of, curtain, desktop_state, exists, exstyle, framed, has_region,
    message_windows_of, on_screen, owner, panel_cut, rect, style, title, visible, visible_windows_of, windows_of,
    GLFW_HELPER_TITLE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[path = "../shared/events.rs"]
mod events;
#[allow(unused_imports)] // chaque scenario n'utilise qu'une partie des outils
pub use events::Events;

#[path = "../shared/sampler.rs"]
mod sampler;
#[allow(unused_imports)]
pub use sampler::Sampler;
