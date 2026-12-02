//! Partie COMMUNE de la Scene : l'API publique [`GameHost`] et l'etat du lancement que Windows et X11 partagent.
//!
//! Chaque systeme fournit un [`Backend`] (son `Shared` : fenetres, fils, verrou d'etat) ; tout ce qui ne depend pas du systeme
//! (deroulement du rideau, suivi des etapes, fermeture, panneau, contrat avec le launcher) est ecrit ICI une seule fois. Avant cette
//! factorisation, les deux `GameHost` etaient des copies qui avaient deja diverge (filtre du bruit repete absent sous Windows).
//!
//! L'etat de chaque systeme contient un [`Common`] et y donne acces par `Deref` : le code propre au systeme continue d'ecrire
//! `st.current`, `st.pids`... sans savoir quels champs sont communs.

use std::sync::Arc;

mod backend;
mod closing;
mod common;
mod launch;
mod view;

pub use backend::Backend;
pub use common::Common;

/// La Scene : zone de jeu dans la fenetre du launcher, rideau, et jeu courant. Meme API sous Windows et sous X11.
/// CONTRAT avec le launcher (voir `crate::health`) : signatures figees.
pub struct GameHost<B: Backend> {
    s: Arc<B>,
}

impl<B: Backend> Drop for GameHost<B> {
    fn drop(&mut self) {
        self.s.shutdown();
    }
}
