//! Ce qu'un système fournit à la Scène commune.

use super::common::Common;
use crate::flow::Event;
use crate::health::{FallbackReason, Observer};
use crate::observer::ObserverSlot;
use std::hash::Hash;
use std::ops::DerefMut;
use std::sync::{Arc, MutexGuard};

/// Ce qu'un systeme fournit a la Scene commune. Les appels venant de [`GameHost`] partent du fil de l'appelant ; le verrou d'etat
/// n'est jamais tenu pendant `run`, `reveal`, `ask_close`, `fallback` ni `log`.
pub trait Backend: Send + Sync + 'static {
    /// Identifiant d'une fenetre (HWND, XID).
    type Win: Copy + Eq + Hash;
    /// Etat du systeme, qui contient la part commune.
    type State: DerefMut<Target = Common<Self::Win>>;
    /// Effets d'une transition de la machine, a executer verrou relache.
    type Todo;

    /// Cree la zone du jeu dans la fenetre `parent` du launcher et demarre les fils de l'hote.
    fn install(parent: isize) -> Result<Arc<Self>, String>;
    fn lock(&self) -> MutexGuard<'_, Self::State>;
    /// Journal de l'hote (`HostEvent::Log`).
    fn log(&self, m: String);
    /// L'observateur de l'appelant.
    fn observer(&self) -> &ObserverSlot;
    fn set_observer(&self, observer: Observer) {
        self.observer().set(observer);
    }
    /// Passe `ev` a la machine et applique sous le verrou la part des effets qui ne touche que l'etat.
    fn dispatch(st: &mut Self::State, ev: Event) -> Self::Todo;
    /// Le rideau a ete (re)ferme par cette transition.
    fn shows_curtain(todo: &Self::Todo) -> bool;
    /// La transition a produit au moins un effet.
    fn has_effects(todo: &Self::Todo) -> bool;
    /// Execute les effets qui touchent les fenetres.
    fn run(&self, todo: &Self::Todo);
    /// Recale la zone du jeu et le rideau sur `view`.
    fn sync(&self);
    /// Echelle d'affichage du launcher (1.0 = 100 %), pour le rendu du rideau. Par defaut sans effet : Windows relit le DPI de sa
    /// fenetre a chaque rendu.
    fn set_scale(&self, _scale: f32) {}
    /// Remise a zero de la part propre au systeme pour un nouveau jeu surveille (sous le verrou).
    fn reset_for_watch(st: &mut Self::State);
    /// Commence a guetter les fenetres du jeu `pid` (verrou relache), et relance le minuteur du rideau.
    fn start_watch(&self, pid: u32);
    /// Ouverture du rideau (`cancel` : la fermeture du jeu est abandonnee, il reste dans la Scene).
    fn reveal(&self, cancel: bool);
    /// Demande a la fenetre `w` de se fermer comme le ferait le joueur (croix de la fenetre).
    fn ask_close(&self, w: Self::Win);
    /// REPLI : la Scene renonce pour le lancement en cours (voir chaque systeme). Faux s'il n'y avait rien a rendre.
    fn fallback(&self, reason: FallbackReason, detail: String) -> bool;
    /// Fin de l'hote (`Drop` du [`GameHost`]) : rendre le jeu et liberer ce qui doit l'etre.
    fn shutdown(&self) {}
}
