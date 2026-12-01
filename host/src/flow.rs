//! Deroulement de la vue (launcher <-> rideau <-> jeu) : machine a etats EXPLICITE et PURE.
//!
//! Aucun appel systeme ici : la couche Win32 (`win`) traduit ce qui se passe en [`Event`], les passe a [`Machine::apply`] avec
//! l'heure courante, puis execute les [`Effect`] rendus. Le temps est toujours un parametre (jamais `Instant::now()` ici) : tout
//! est testable sans fenetre, a la milliseconde pres.
//!
//! Le rideau a trois positions : retire ([`Flow::Launcher`], [`Flow::Pending`], [`Flow::InGame`], [`Flow::Panel`]), ferme ou en
//! train de se fermer ([`Flow::Closing`], [`Flow::Loading`], [`Flow::Held`], [`Flow::Switching`]) et en train de s'ouvrir
//! ([`Flow::Revealing`]). La fenetre du jeu n'est posee sur la zone de jeu, ou retiree, qu'a l'abri des panneaux fermes.

use std::time::Instant;

/// Fermeture des deux panneaux.
pub const CLOSE_MS: f32 = 520.0;
/// Apparition du contenu (logo, titre, barre) une fois les panneaux fermes.
pub const CARD_IN_MS: f32 = 260.0;
/// Passage launcher <-> jeu : l'ecran de chargement n'apparait que si le basculement dure plus que ca (sinon : panneaux seuls).
pub const QUICK_CARD_DELAY_MS: f32 = 2000.0;
/// Delai avant l'ouverture (le contenu s'efface d'abord).
pub const OPEN_DELAY_MS: f32 = 170.0;
/// Ouverture des deux panneaux.
pub const OPEN_MS: f32 = 650.0;
/// Legendes du rideau (voir `curtain::Model::caption`).
pub const CAPTION_SWITCH: &str = "Changement de modpack";
pub const CAPTION_TO_LAUNCHER: &str = "Retour au launcher";
pub const CAPTION_TO_GAME: &str = "Retour au jeu";
/// Panneaux consideres comme fermes a partir de ce niveau.
const COVERED: f32 = 0.999;

/// Allure des panneaux. `Calm` (mouvement reduit, preference systeme) : aucun glissement, les panneaux sont poses puis retires d'un
/// bloc. Les fondus du contenu (opacite, pas un mouvement) et le delai d'ouverture restent : c'est ce delai, panneaux fermes, qui
/// cache la pose ou le retrait de la fenetre du jeu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pace {
    #[default]
    Normal,
    Calm,
}

impl Pace {
    /// Duree de la fermeture des panneaux.
    pub fn close_ms(self) -> f32 {
        match self {
            Pace::Normal => CLOSE_MS,
            Pace::Calm => 0.0,
        }
    }

    /// Duree de l'ouverture des panneaux.
    pub fn open_ms(self) -> f32 {
        match self {
            Pace::Normal => OPEN_MS,
            Pace::Calm => 0.0,
        }
    }
}

/// Part ecoulee d'une duree `dur` apres `e` ms ; une duree nulle est terminee des son debut (jamais de division par zero).
fn part(e: f32, dur: f32) -> f32 {
    if dur > 0.0 {
        e / dur
    } else if e >= 0.0 {
        1.0
    } else {
        0.0
    }
}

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

/// Acceleration puis ralentissement (cubique), 0..1 -> 0..1.
pub fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

fn ms(now: Instant, from: Instant) -> f32 {
    now.saturating_duration_since(from).as_secs_f32() * 1000.0
}

impl Flow {
    /// Vue visee : ce que le joueur verra une fois le rideau retire.
    pub fn view(&self) -> View {
        match *self {
            Flow::Launcher => View::Launcher,
            Flow::Pending | Flow::InGame | Flow::Panel { .. } | Flow::Closing { .. } | Flow::Loading { .. } => {
                View::Game
            }
            Flow::Held { to, .. } | Flow::Switching { to, .. } | Flow::Revealing { to, .. } => to,
        }
    }

    /// La fenetre du jeu est posee sur la zone de jeu.
    pub fn placed(&self) -> bool {
        match *self {
            Flow::Launcher | Flow::Pending => false,
            Flow::InGame | Flow::Panel { .. } => true,
            Flow::Closing { placed, .. }
            | Flow::Loading { placed, .. }
            | Flow::Held { placed, .. }
            | Flow::Switching { placed, .. }
            | Flow::Revealing { placed, .. } => placed,
        }
    }

    /// Le rideau est a l'ecran (ferme, en fermeture ou en ouverture).
    pub fn curtain_on(&self) -> bool {
        !matches!(self, Flow::Launcher | Flow::Pending | Flow::InGame | Flow::Panel { .. })
    }

    /// Le joueur est dans le jeu : fenetre du jeu posee, rideau retire.
    pub fn in_game(&self) -> bool {
        matches!(self, Flow::InGame | Flow::Panel { .. })
    }

    /// Largeur du panneau « en jeu » (0 = ferme).
    pub fn panel_width(&self) -> i32 {
        match *self {
            Flow::Panel { width } => width,
            _ => 0,
        }
    }

    /// Ce que le rideau affiche.
    pub fn content(&self) -> Content {
        match *self {
            Flow::Closing { .. } => Content::Close,
            Flow::Loading { bar, .. } => Content::Launch(bar),
            Flow::Revealing { content, .. } => content,
            _ => Content::Wait,
        }
    }

    /// Fermeture en cours ou terminee : (animation, contenu differe de `QUICK_CARD_DELAY_MS`).
    fn shut(&self) -> Option<(Shut, bool)> {
        match *self {
            Flow::Closing { shut, .. } | Flow::Loading { shut, .. } | Flow::Held { shut, .. } => Some((shut, false)),
            Flow::Switching { shut, .. } => Some((shut, true)),
            _ => None,
        }
    }

    /// Etat des panneaux a `now` : (fermeture 0..1, opacite du contenu 0..1).
    pub fn levels(&self, now: Instant, pace: Pace) -> (f32, f32) {
        if let Flow::Revealing { open, .. } = *self {
            // ouverture : le contenu s'efface, puis les panneaux s'ecartent
            let e = ms(now, open.from);
            let card = (1.0 - e / (OPEN_DELAY_MS * 0.9)).clamp(0.0, 1.0) * open.card0;
            return (open.cover0 * (1.0 - ease(part(e - OPEN_DELAY_MS, pace.open_ms()))), card);
        }
        match self.shut() {
            Some((shut, quick)) => {
                let e = ms(now, shut.from);
                let cover = shut.cover0 + (1.0 - shut.cover0) * ease(part(e, pace.close_ms()));
                let delay = if quick { QUICK_CARD_DELAY_MS } else { 0.0 };
                let card = ((e - pace.close_ms() - delay) / CARD_IN_MS).clamp(0.0, 1.0);
                (cover, if cover >= COVERED { card } else { 0.0 })
            }
            None => (0.0, 0.0),
        }
    }

    /// Panneaux fermes : on peut basculer dessous sans que le joueur voie la coupure.
    pub fn covered(&self, now: Instant, pace: Pace) -> bool {
        self.shut().is_some() && self.levels(now, pace).0 >= COVERED
    }

    fn set_placed(&mut self, v: bool) {
        match self {
            Flow::Closing { placed, .. }
            | Flow::Loading { placed, .. }
            | Flow::Held { placed, .. }
            | Flow::Switching { placed, .. }
            | Flow::Revealing { placed, .. } => *placed = v,
            Flow::InGame | Flow::Panel { .. } if !v => *self = Flow::Pending,
            _ => {}
        }
    }

    /// Debut d'ouverture a `now`, en continuite avec l'etat courant des panneaux et du contenu.
    fn open(&self, now: Instant, pace: Pace) -> Open {
        let (cover, card) = self.levels(now, pace);
        Open { from: now, cover0: if cover >= COVERED { 1.0 } else { cover }, card0: card }
    }
}

/// La machine : l'etat de la vue et les trois faits qui le traversent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    flow: Flow,
    /// La fenetre du jeu surveille est connue (apparue).
    window: bool,
    /// Un processus de jeu est rattache (surveille).
    attached: bool,
    /// Fermeture propre de l'ancien jeu en cours : sa fin n'est pas un retour au launcher, et le lancement qui suit prend la
    /// seconde moitie de la barre.
    closing: bool,
    /// Allure des panneaux (mouvement reduit).
    pace: Pace,
}

impl Default for Machine {
    fn default() -> Self {
        Machine::new()
    }
}

impl Machine {
    pub fn new() -> Machine {
        Machine { flow: Flow::Launcher, window: false, attached: false, closing: false, pace: Pace::Normal }
    }

    /// Mouvement reduit : les panneaux ne glissent plus (voir [`Pace`]). Pris en compte tout de suite, animation en cours comprise.
    pub fn set_calm(&mut self, calm: bool) {
        self.pace = if calm { Pace::Calm } else { Pace::Normal };
    }

    pub fn calm(&self) -> bool {
        self.pace == Pace::Calm
    }

    pub fn flow(&self) -> Flow {
        self.flow
    }

    pub fn view(&self) -> View {
        self.flow.view()
    }

    pub fn in_game(&self) -> bool {
        self.flow.in_game()
    }

    pub fn panel_width(&self) -> i32 {
        self.flow.panel_width()
    }

    pub fn content(&self) -> Content {
        self.flow.content()
    }

    pub fn levels(&self, now: Instant) -> (f32, f32) {
        self.flow.levels(now, self.pace)
    }

    /// Une fermeture propre de l'ancien jeu est en cours.
    pub fn closing(&self) -> bool {
        self.closing
    }

    /// La fenetre du jeu est connue.
    pub fn window(&self) -> bool {
        self.window
    }

    /// Un processus de jeu est rattache.
    pub fn attached(&self) -> bool {
        self.attached
    }

    /// Cadence du minuteur dans l'etat courant.
    pub fn cadence(&self) -> Cadence {
        if self.flow.curtain_on() {
            Cadence::Fast
        } else if self.attached {
            Cadence::Slow
        } else {
            Cadence::Off
        }
    }

    /// Transition sans mutation : (nouvel etat, effets).
    pub fn step(mut self, ev: Event, now: Instant) -> (Machine, Vec<Effect>) {
        let fx = self.apply(ev, now);
        (self, fx)
    }

    /// Applique `ev` a l'instant `now` et rend les effets a executer, dans l'ordre.
    pub fn apply(&mut self, ev: Event, now: Instant) -> Vec<Effect> {
        let mut fx = Vec::new();
        match ev {
            Event::BeginLaunch => {
                // la fermeture de l'ancien jeu vient d'occuper la premiere moitie de la barre
                let bar = if self.closing { Bar::SecondHalf } else { Bar::Full };
                self.closing = false;
                let (shut, placed) = self.cover(now, &mut fx);
                self.flow = Flow::Loading { shut, placed, bar };
            }
            Event::BeginClose => {
                self.closing = true;
                let (shut, placed) = self.cover(now, &mut fx);
                self.flow = Flow::Closing { shut, placed };
            }
            Event::Hold => {
                if self.flow.shut().is_some() {
                    fx.push(Effect::ShowCurtain { fresh: false }); // deja ferme : seul le texte change
                } else {
                    let to = self.flow.view();
                    let (shut, placed) = self.cover(now, &mut fx);
                    self.flow = Flow::Held { shut, to, placed };
                }
            }
            Event::Reveal => self.reveal(now, &mut fx),
            Event::CloseAbandoned => self.abandon_close(),
            Event::CancelClose => {
                self.abandon_close();
                self.reveal(now, &mut fx);
            }
            Event::GameExited => {
                self.close_panel(&mut fx);
                if self.closing {
                    fx.push(Effect::CloseBarDone);
                } else {
                    self.leave(now, &mut fx);
                }
            }
            Event::Leave => self.leave(now, &mut fx),
            Event::SetView(to) => {
                self.close_panel(&mut fx);
                // deja la bonne vue et aucun basculement en cours : rien a faire
                if self.flow.view() != to || matches!(self.flow, Flow::Switching { .. }) {
                    let (shut, placed) = self.cover(now, &mut fx);
                    self.flow = Flow::Switching { shut, to, placed };
                }
            }
            Event::Watch => {
                self.close_panel(&mut fx);
                self.attached = true;
                self.window = false;
                self.flow.set_placed(false);
            }
            Event::WindowShown => self.window = true,
            Event::PanelOpen { width } => {
                if self.flow == Flow::InGame && self.window {
                    self.flow = Flow::Panel { width };
                    fx.push(Effect::SyncGame);
                }
            }
            Event::PanelClose => {
                if self.close_panel(&mut fx) {
                    fx.push(Effect::FocusGame);
                }
            }
            Event::Tick => self.tick(now, &mut fx),
        }
        fx
    }

    /// Ferme le panneau « en jeu » s'il est ouvert. Vrai s'il l'etait.
    fn close_panel(&mut self, fx: &mut Vec<Effect>) -> bool {
        let was = matches!(self.flow, Flow::Panel { .. });
        if was {
            self.flow = Flow::InGame;
            fx.push(Effect::ClearRegion);
        }
        was
    }

    /// Ferme le rideau (ou le laisse ferme) : animation a reprendre et position de la fenetre du jeu. Depuis une ouverture en cours,
    /// les panneaux repartent de leur position actuelle.
    fn cover(&mut self, now: Instant, fx: &mut Vec<Effect>) -> (Shut, bool) {
        self.close_panel(fx);
        let placed = self.flow.placed();
        let (shut, fresh) = match self.flow.shut() {
            Some((shut, _)) => (shut, false),
            None if self.flow.curtain_on() => (Shut { from: now, cover0: self.flow.levels(now, self.pace).0 }, false),
            None => (Shut { from: now, cover0: 0.0 }, true),
        };
        fx.push(Effect::ShowCurtain { fresh });
        (shut, placed)
    }

    fn reveal(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        let open = self.flow.open(now, self.pace);
        match self.flow {
            Flow::Loading { placed, bar, .. } => {
                self.flow = Flow::Revealing { open, to: View::Game, placed, content: Content::Launch(bar) }
            }
            Flow::Closing { placed, .. } => {
                self.flow = Flow::Revealing { open, to: View::Game, placed, content: Content::Close }
            }
            Flow::Held { to, placed, .. } => self.flow = Flow::Revealing { open, to, placed, content: Content::Wait },
            // rideau deja retire sur la vue « jeu » alors que la fenetre attendait hors ecran : elle arrive telle quelle
            Flow::Pending if self.window => {
                self.flow = Flow::InGame;
                fx.push(Effect::PlaceGame);
            }
            // un basculement se rouvre tout seul ; ailleurs il n'y a rien a ouvrir
            _ => {}
        }
    }

    fn abandon_close(&mut self) {
        self.closing = false;
        match self.flow {
            Flow::Closing { shut, placed } => self.flow = Flow::Held { shut, to: View::Game, placed },
            Flow::Revealing { open, to, placed, content: Content::Close } => {
                self.flow = Flow::Revealing { open, to, placed, content: Content::Wait }
            }
            _ => {}
        }
    }

    /// Le jeu est parti : retour au launcher sous les panneaux.
    fn leave(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        self.close_panel(fx);
        self.closing = false;
        self.attached = false;
        self.window = false;
        self.flow.set_placed(false); // la fenetre du jeu n'existe plus : rien a cacher
        fx.push(Effect::Detach);
        let (shut, _) = self.cover(now, fx);
        self.flow = Flow::Switching { shut, to: View::Launcher, placed: false };
    }

    fn tick(&mut self, now: Instant, fx: &mut Vec<Effect>) {
        // 1. pose / retrait de la fenetre du jeu : seulement sous les panneaux fermes (ou pendant qu'ils s'ouvrent sur le jeu)
        let covered = self.flow.covered(now, self.pace);
        if self.window {
            let (to, placed) = (self.flow.view(), self.flow.placed());
            if to == View::Game && !placed && (covered || matches!(self.flow, Flow::Revealing { .. })) {
                self.flow.set_placed(true);
                fx.push(Effect::PlaceGame);
            } else if to == View::Launcher && placed && covered {
                self.flow.set_placed(false);
                fx.push(Effect::HideGame);
            }
        }
        // 2. basculement fait sous les panneaux (ou plus de fenetre de jeu a attendre) : ils se rouvrent
        if let Flow::Switching { to, placed, .. } = self.flow {
            if covered && (placed == (to == View::Game) || !self.window) {
                self.flow =
                    Flow::Revealing { open: self.flow.open(now, self.pace), to, placed, content: Content::Wait };
            }
        }
        // 3. panneaux ouverts : le rideau se retire
        if let Flow::Revealing { open, to, placed, .. } = self.flow {
            if ms(now, open.from) >= OPEN_DELAY_MS + self.pace.open_ms() {
                self.flow = match (to, placed) {
                    (View::Game, true) => Flow::InGame,
                    (View::Game, false) => Flow::Pending,
                    (View::Launcher, false) => Flow::Launcher,
                    (View::Launcher, true) => {
                        fx.push(Effect::HideGame); // ouverture forcee avant le retrait : jamais de jeu visible sur la vue launcher
                        Flow::Launcher
                    }
                };
                self.closing = false;
                fx.push(Effect::HideCurtain);
            }
        }
        fx.push(Effect::Timer(self.cadence()));
    }
}

#[cfg(test)]
mod tests;
