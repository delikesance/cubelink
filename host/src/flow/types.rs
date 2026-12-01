//! Vocabulaire du flux : vues, barre, contenu, événements, effets.

use std::time::Instant;

/// Ce que le joueur doit voir une fois le rideau retire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Launcher,
    Game,
}

/// Portion de la barre occupee par un lancement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    /// Lancement simple : toute la barre.
    Full,
    /// Changement de modpack : la fermeture de l'ancien jeu a occupe 0-50 %, le lancement occupe 50-100 %.
    SecondHalf,
}

/// Ce que le rideau affiche sous le titre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// « Un instant… », barre pleine (basculement, annulation, rideau tenu a la main).
    Wait,
    /// Fermeture propre de l'ancien jeu : premiere moitie de la barre.
    Close,
    /// Etapes du lancement.
    Launch(Bar),
}

/// Avancement affiche pour un avancement brut `raw` (0..1) du suivi correspondant a `content`.
pub fn bar_fraction(content: Content, raw: f32) -> f32 {
    match content {
        Content::Wait => 1.0,
        Content::Close => raw * 0.5,
        Content::Launch(Bar::Full) => raw,
        Content::Launch(Bar::SecondHalf) => 0.5 + 0.5 * raw,
    }
}

/// Panneaux qui se ferment (puis restent fermes) : depart et position de depart (continuite si on referme en cours d'ouverture).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shut {
    pub from: Instant,
    pub cover0: f32,
}

/// Panneaux qui s'ouvrent : depart, position des panneaux et opacite du contenu a cet instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Open {
    pub from: Instant,
    pub cover0: f32,
    pub card0: f32,
}

/// Etat de la vue. `placed` : la fenetre du jeu est posee sur la zone de jeu, sous le rideau (sinon hors ecran ou cachee).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flow {
    /// Rideau retire, le launcher est visible.
    Launcher,
    /// Rideau retire, vue « jeu » demandee, mais la fenetre du jeu n'est pas posee (pas encore apparue, ou le jeu n'a pas encore
    /// annonce qu'il est pret) : le launcher reste visible en attendant [`Event::Reveal`] ou un nouveau basculement.
    Pending,
    /// Rideau retire, le joueur est dans le jeu.
    InGame,
    /// Dans le jeu, panneau « en jeu » ouvert : bande de `width` px decoupee a droite de la fenetre du jeu.
    Panel { width: i32 },
    /// Changement de modpack, premiere moitie : les panneaux sont fermes sur l'ancien jeu, qui se ferme proprement.
    Closing { shut: Shut, placed: bool },
    /// Lancement : panneaux fermes, etapes du chargement ; l'ouverture attend [`Event::Reveal`].
    Loading { shut: Shut, placed: bool, bar: Bar },
    /// Rideau tenu ferme ([`Event::Hold`]) ou fermeture abandonnee : l'ouverture attend [`Event::Reveal`].
    Held { shut: Shut, to: View, placed: bool },
    /// Basculement launcher <-> jeu (ou retour au launcher a la fin du jeu) : les panneaux se ferment, la fenetre du jeu est posee
    /// ou retiree dessous, puis ils se rouvrent tout seuls.
    Switching { shut: Shut, to: View, placed: bool },
    /// Les panneaux s'ouvrent sur `to`.
    Revealing { open: Open, to: View, placed: bool, content: Content },
}

/// Ce qui arrive a la vue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Un lancement commence (`begin`) : apres une fermeture propre, il occupe la seconde moitie de la barre.
    BeginLaunch,
    /// Un changement de modpack commence (`begin_close`) : fermeture propre de l'ancien jeu.
    BeginClose,
    /// Fermer le rideau sans rien changer d'autre.
    Hold,
    /// Le jeu est pret, ouvrir le rideau (`reveal`).
    Reveal,
    /// L'ancien jeu ne s'est pas ferme a temps : il reste en place, le rideau reste ferme (l'appelant decidera).
    CloseAbandoned,
    /// Idem, et le rideau se rouvre sur l'ancien jeu (`cancel_close`).
    CancelClose,
    /// La tache de jeu est terminee (`run_finished`) : pendant une fermeture propre, la barre atteint 50 % et rien d'autre ; sinon
    /// retour au launcher.
    GameExited,
    /// Retour au launcher sans condition : le jeu n'est plus dans la Scene. C'est aussi le REPLI (`GameHost::release`, adoption
    /// impossible, aucune fenetre) : la couche systeme rend sa fenetre au jeu, la machine rouvre le rideau sur le launcher.
    Leave,
    /// Basculer vers le jeu ou le launcher sans arreter le jeu (`set_view`).
    SetView(View),
    /// Un nouveau processus de jeu est surveille (`watch`) : sa fenetre n'existe pas encore.
    Watch,
    /// La fenetre du jeu est apparue (adoptee et affichee par le jeu).
    WindowShown,
    /// Ouvrir le panneau « en jeu » (accepte seulement dans le jeu).
    PanelOpen { width: i32 },
    /// Fermer le panneau « en jeu ».
    PanelClose,
    /// Battement du minuteur du rideau.
    Tick,
}

/// Cadence du minuteur du rideau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    /// Ni animation ni jeu : plus aucun reveil.
    Off,
    /// Animation en cours.
    Fast,
    /// Jeu rattache, rideau retire : filet de securite lent.
    Slow,
}

/// Ce que la couche systeme doit faire apres une transition, dans l'ordre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Afficher le rideau au-dessus de la zone de jeu et l'animer ; `fresh` : il etait retire (les panneaux partent de zero).
    ShowCurtain { fresh: bool },
    /// Les panneaux sont ouverts : retirer le rideau.
    HideCurtain,
    /// Poser la fenetre du jeu sur la zone de jeu (sous le rideau).
    PlaceGame,
    /// Cacher la fenetre du jeu (le launcher redevient visible).
    HideGame,
    /// Le panneau « en jeu » se ferme : rendre a la fenetre du jeu toute sa surface.
    ClearRegion,
    /// Rendre le premier plan au jeu.
    FocusGame,
    /// Recaler la fenetre du jeu (decoupe du panneau comprise).
    SyncGame,
    /// Le jeu est parti : oublier ses fenetres et son suivi, retirer la surveillance.
    Detach,
    /// L'ancien jeu s'est ferme : la barre de fermeture atteint 50 %.
    CloseBarDone,
    /// Cadence du minuteur (rendue a chaque battement).
    Timer(Cadence),
}
