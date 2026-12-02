//! Vue (launcher ou jeu), panneau et réglages de l'hôte.

use super::backend::Backend;
use super::GameHost;
use crate::flow::{Event, View, CAPTION_TO_GAME, CAPTION_TO_LAUNCHER};
use crate::guard::Guards;
use crate::health::{FallbackReason, Observer};

impl<B: Backend> GameHost<B> {
    /// Bascule entre le jeu (`true`) et le launcher (`false`) avec l'animation de rideau, sans arreter le jeu.
    pub fn set_view(&self, game: bool) {
        let todo = {
            let mut st = self.s.lock();
            let todo = B::dispatch(&mut st, Event::SetView(if game { View::Game } else { View::Launcher }));
            if B::shows_curtain(&todo) {
                st.title.clear();
                st.caption = if game { CAPTION_TO_GAME } else { CAPTION_TO_LAUNCHER }.to_string();
            }
            todo
        };
        self.s.run(&todo);
    }

    /// Le joueur est dans le jeu : fenetre du jeu affichee, rideau retire, aucun basculement en cours.
    pub fn in_game(&self) -> bool {
        self.s.lock().machine.in_game()
    }

    /// Panneau « en jeu » ouvert ?
    pub fn panel(&self) -> bool {
        self.s.lock().machine.panel_width() > 0
    }

    /// Ouvre (bande de `width_px` a droite du jeu, le launcher apparait dessous) ou ferme le panneau. A l'ouverture : refuse (faux)
    /// hors du jeu (chargement, rideau, launcher visible). A la fermeture : le jeu retrouve le premier plan. Vrai si l'etat a change.
    pub fn set_panel(&self, open: bool, width_px: i32) -> bool {
        let ev = if open { Event::PanelOpen { width: width_px.max(1) } } else { Event::PanelClose };
        let todo = B::dispatch(&mut self.s.lock(), ev);
        self.s.run(&todo);
        B::has_effects(&todo)
    }

    /// (un jeu est rattache, la zone du jeu est celle qu'on voit)
    pub fn view(&self) -> (bool, bool) {
        let st = self.s.lock();
        (!st.pids.is_empty(), st.machine.view() == View::Game)
    }

    /// Delais de garde (voir `crate::guard`). Les valeurs par defaut sont celles de production ; les tests d'integration les
    /// raccourcissent.
    pub fn set_guards(&self, guards: Guards) {
        self.s.lock().guards = guards;
    }

    /// Installe l'observateur des evenements de sante (remplace le precedent).
    pub fn set_observer(&self, observer: Observer) {
        self.s.set_observer(observer);
    }

    /// Echelle d'affichage du launcher (facteur d'echelle de sa fenetre), a transmettre a chaque recalage : le rideau (logo, titre,
    /// barre) est dessine a cette echelle et redessine tout de suite si elle change. Valeur non finie ou < 1 : ramenee a 1.
    pub fn set_scale(&self, scale: f32) {
        self.s.set_scale(scale);
    }

    /// Mouvement reduit (preference systeme) : le rideau ne s'anime plus (panneaux poses / retires sans glissement, logo fige).
    pub fn set_calm(&self, calm: bool) {
        self.s.lock().machine.set_calm(calm);
    }

    /// Rend au jeu sa fenetre (cadre, position visible, plus de proprietaire ni de scene), rouvre le rideau sur le launcher et
    /// arrete la surveillance pour CE lancement ; emet `HostEvent::Fallback { reason: Requested, .. }`. Sans jeu : sans effet.
    pub fn release(&self, detail: &str) {
        self.s.fallback(FallbackReason::Requested, detail.to_string());
    }

    /// Lancement CACHE : le jeu n'affichera pas sa fenetre lui-meme (Windows : `STARTUPINFO` avec `SW_HIDE` ; X11 : fenetre creee
    /// invisible). A appeler apres `begin` et avant `watch` ; vaut pour CE lancement, `begin` le remet a faux. L'hote tient alors la
    /// fenetre adoptee pour celle du jeu sans attendre qu'il l'affiche, l'affiche lui-meme a la pose, et GARANTIT qu'elle soit
    /// montree si la Scene renonce (tout repli) : jamais de jeu invisible. Un jeu qui s'affiche lui-meme suit le chemin habituel.
    pub fn expect_hidden(&self, hidden: bool) {
        self.s.lock().expect_hidden = hidden;
    }

    /// Le lancement en cours est toujours dans la Scene (faux apres un repli, jusqu'au prochain `begin`).
    pub fn staged(&self) -> bool {
        !self.s.lock().fell_back
    }
}
