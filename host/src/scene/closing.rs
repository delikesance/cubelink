//! Ouverture et fermeture du rideau, fermeture du jeu.

use super::backend::Backend;
use super::GameHost;
use crate::flow::{Event, CAPTION_SWITCH, CAPTION_TO_LAUNCHER};
use crate::progress::Closer;

impl<B: Backend> GameHost<B> {
    /// Ouvre le rideau (les panneaux s'ecartent et decouvrent le jeu).
    pub fn reveal(&self) {
        self.s.reveal(false);
    }

    /// Debut d'un changement de modpack : les panneaux se ferment sur le jeu en cours et la barre suit sa fermeture (0-50 %).
    pub fn begin_close(&self, title: &str) {
        let todo = {
            let mut st = self.s.lock();
            let todo = B::dispatch(&mut st, Event::BeginClose);
            st.closer = Some(Closer::new());
            st.tracker = None;
            st.title = title.to_string();
            st.caption = CAPTION_SWITCH.to_string();
            todo
        };
        self.s.log("changement de modpack : rideau ferme sur le jeu en cours".into());
        self.s.run(&todo);
    }

    /// Demande au jeu de se fermer comme le ferait le joueur (croix de la fenetre : `WM_CLOSE`, `WM_DELETE_WINDOW`) : il quitte le
    /// monde, enregistre, s'eteint. Vaut aussi pour un jeu rendu par un repli (sa fenetre est connue jusqu'au prochain `watch`).
    pub fn request_close(&self) {
        let windows = {
            let mut st = self.s.lock();
            st.close_asked = true;
            st.close_targets()
        };
        self.s.log(format!("fermeture demandee au jeu ({} fenetre(s))", windows.len()));
        for w in windows {
            self.s.ask_close(w);
        }
    }

    /// La tache de jeu est terminee (arret du jeu, echec du lancement ou kill). Pendant un changement de modpack (fermeture
    /// demandee) : la barre atteint 50 % et rien d'autre ; sinon retour au launcher avec la meme animation de rideau. Apres un
    /// repli le rideau est deja rouvert sur le launcher : la fin du jeu rendu ne rejoue aucune animation.
    pub fn run_finished(&self) {
        let todo = {
            let mut st = self.s.lock();
            st.released.clear();
            st.gen += 1; // le jeu est parti : plus rien a guetter pour lui
            if st.fell_back && !st.machine.closing() && !st.machine.attached() {
                None
            } else {
                let todo = B::dispatch(&mut st, Event::GameExited);
                if B::shows_curtain(&todo) {
                    st.title.clear();
                    st.caption = CAPTION_TO_LAUNCHER.to_string();
                }
                Some(todo)
            }
        };
        self.s
            .log(if todo.is_some() { "jeu termine" } else { "jeu termine (il avait ete rendu : rien a faire)" }.into());
        if let Some(todo) = todo {
            self.s.run(&todo);
        }
    }

    /// Le jeu ne s'est pas ferme dans le delai : on le laisse tranquille (jamais force) et on rouvre le rideau sur lui.
    pub fn cancel_close(&self) {
        self.s.reveal(true);
    }
}
