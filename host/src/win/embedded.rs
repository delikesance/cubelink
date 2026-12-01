//! La zone de jeu vit dans la fenetre du launcher.
//!
//! SDL3 n'accorde le focus clavier (et donc la souris relative) qu'a la fenetre qui est AU PREMIER PLAN de Windows
//! (`GetForegroundWindow() == hwnd`) : une fenetre fille n'y arrive jamais. Le jeu reste donc une fenetre de premier niveau, sans
//! cadre, POSSEDEE par celle du launcher (toujours au-dessus d'elle, absente de la barre des taches, reduite avec elle), et on la
//! cale exactement sur la zone de jeu a chaque deplacement / redimensionnement. Le rideau est une fenetre possedee elle aussi, a
//! transparence par pixel, traversee par la souris, maintenue juste au-dessus du jeu.

mod adoption;
mod curtain;
mod focus;
mod moves;
mod placement;
mod window;

pub(super) use adoption::{adopt, Adoption};
pub(super) use moves::{is_attached, on_detected, on_moved};
pub(super) use placement::{hide_game, settle_pose, show_game, sync};
pub(super) use window::create;
