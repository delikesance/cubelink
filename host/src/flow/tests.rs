use super::*;
use std::time::Duration;

/// Pilote de test : horloge simulee, journal des effets.
struct Sim {
    m: Machine,
    t0: Instant,
    now: Instant,
}

impl Sim {
    fn new() -> Sim {
        let t0 = Instant::now();
        Sim { m: Machine::new(), t0, now: t0 }
    }

    fn send(&mut self, ev: Event) -> Vec<Effect> {
        self.m.apply(ev, self.now)
    }

    /// Avance de `ms` millisecondes par battements de 16 ms ; rend tous les effets (hors cadence) et verifie au passage que
    /// le niveau des panneaux ne saute jamais.
    fn run(&mut self, ms: u64) -> Vec<Effect> {
        let end = self.now + Duration::from_millis(ms);
        let mut all = Vec::new();
        let mut last = self.m.levels(self.now).0;
        while self.now < end {
            self.now = (self.now + Duration::from_millis(16)).min(end);
            let before = self.m.levels(self.now).0;
            // pente maximale de `ease` : 3, soit 0,093 par battement de 16 ms sur CLOSE_MS
            assert!(
                (before - last).abs() < 0.1,
                "saut des panneaux entre deux battements : {last} -> {before} ({:?})",
                self.m.flow()
            );
            let fx = self.m.apply(Event::Tick, self.now);
            let after = self.m.levels(self.now).0;
            assert!(
                (after - before).abs() < 0.002,
                "saut des panneaux dans un battement : {before} -> {after} ({:?})",
                self.m.flow()
            );
            last = after;
            all.extend(fx.into_iter().filter(|e| !matches!(e, Effect::Timer(_))));
        }
        all
    }

    fn cover(&self) -> f32 {
        self.m.levels(self.now).0
    }

    fn card(&self) -> f32 {
        self.m.levels(self.now).1
    }

    fn at_ms(&self) -> u128 {
        self.now.duration_since(self.t0).as_millis()
    }
}

const REVEAL_MS: u64 = (OPEN_DELAY_MS + OPEN_MS) as u64 + 32;

/// Lancement complet depuis le launcher jusque dans le jeu.
fn launched() -> Sim {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(1500);
    s.send(Event::WindowShown);
    s.run(3000);
    s.send(Event::Reveal);
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::InGame);
    s
}

#[test]
fn courbe_et_constantes() {
    assert_eq!(
        (CLOSE_MS, CARD_IN_MS, QUICK_CARD_DELAY_MS, OPEN_DELAY_MS, OPEN_MS),
        (520.0, 260.0, 2000.0, 170.0, 650.0)
    );
    assert_eq!(ease(-1.0), 0.0);
    assert_eq!(ease(0.0), 0.0);
    assert!((ease(0.5) - 0.5).abs() < 1e-6);
    assert_eq!(ease(1.0), 1.0);
    assert_eq!(ease(7.0), 1.0);
    let mut last = 0.0;
    for i in 0..=100 {
        let v = ease(i as f32 / 100.0);
        assert!(v >= last, "ease doit etre monotone");
        last = v;
    }
}

#[test]
fn lancement_normal() {
    let mut s = Sim::new();
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert_eq!(s.m.cadence(), Cadence::Off);
    // debut : les panneaux partent de zero, toute la barre est au lancement
    assert_eq!(s.send(Event::BeginLaunch), vec![Effect::ShowCurtain { fresh: true }]);
    assert!(matches!(s.m.flow(), Flow::Loading { placed: false, bar: Bar::Full, .. }));
    assert_eq!(s.m.view(), View::Game);
    assert_eq!(s.m.content(), Content::Launch(Bar::Full));
    assert_eq!(s.cover(), 0.0);
    assert_eq!(s.send(Event::Watch), vec![]);
    // la fenetre du jeu apparait AVANT la fin de la fermeture : elle reste hors ecran
    s.run(200);
    s.send(Event::WindowShown);
    assert_eq!(s.run(200), vec![], "rien n'est pose tant que les panneaux ne sont pas fermes");
    assert!(s.cover() < 0.999 && s.card() == 0.0);
    // panneaux fermes : la fenetre est posee dessous, le contenu apparait ensuite
    assert_eq!(s.run(200), vec![Effect::PlaceGame]);
    assert!(matches!(s.m.flow(), Flow::Loading { placed: true, .. }));
    assert_eq!(s.cover(), 1.0);
    s.run(300);
    assert_eq!(s.card(), 1.0);
    assert!(!s.m.in_game(), "pas encore dans le jeu : rideau ferme");
    // le rideau ne s'ouvre jamais tout seul pendant un chargement
    assert_eq!(s.run(5000), vec![]);
    assert!(matches!(s.m.flow(), Flow::Loading { .. }));
    // pret : le contenu s'efface, puis les panneaux s'ecartent
    assert_eq!(s.send(Event::Reveal), vec![]);
    assert!(matches!(
        s.m.flow(),
        Flow::Revealing { to: View::Game, placed: true, content: Content::Launch(Bar::Full), .. }
    ));
    assert_eq!((s.cover(), s.card()), (1.0, 1.0));
    s.run(160);
    assert_eq!(s.cover(), 1.0, "les panneaux attendent que le contenu soit efface");
    assert_eq!(s.card(), 0.0);
    assert_eq!(s.send(Event::Reveal), vec![], "une seconde demande ne relance pas l'ouverture");
    let fx = s.run(REVEAL_MS - 160);
    assert_eq!(fx, vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::InGame);
    assert!(s.m.in_game());
    assert_eq!(s.m.cadence(), Cadence::Slow, "jeu rattache, rideau retire : filet de securite lent");
    assert_eq!(s.m.levels(s.now), (0.0, 0.0));
}

#[test]
fn fenetre_apparue_apres_la_fermeture_est_posee_au_battement_suivant() {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(2000);
    s.send(Event::WindowShown);
    assert_eq!(s.run(16), vec![Effect::PlaceGame]);
}

#[test]
fn changement_de_modpack_barre_monotone() {
    let mut s = launched();
    // premiere moitie : fermeture propre de l'ancien jeu, panneaux fermes sur lui
    assert_eq!(s.send(Event::BeginClose), vec![Effect::ShowCurtain { fresh: true }]);
    assert!(matches!(s.m.flow(), Flow::Closing { placed: true, .. }));
    assert!(s.m.closing());
    let mut bar = Vec::new();
    for raw in [0.0, 0.3, 0.8, 1.0] {
        s.run(300);
        bar.push(bar_fraction(s.m.content(), raw));
    }
    // l'ancien jeu s'arrete : 50 %, et RIEN d'autre (pas de retour au launcher)
    assert_eq!(s.send(Event::GameExited), vec![Effect::CloseBarDone]);
    assert!(matches!(s.m.flow(), Flow::Closing { .. }));
    bar.push(bar_fraction(s.m.content(), 1.0));
    assert_eq!(*bar.last().unwrap(), 0.5);
    assert_eq!(s.run(500), vec![], "le rideau reste ferme entre les deux jeux");
    // seconde moitie : lancement du nouveau jeu, sans rouvrir ni refermer
    let shut_before = match s.m.flow() {
        Flow::Closing { shut, .. } => shut,
        f => panic!("{f:?}"),
    };
    assert_eq!(s.send(Event::BeginLaunch), vec![Effect::ShowCurtain { fresh: false }]);
    assert!(matches!(s.m.flow(), Flow::Loading { bar: Bar::SecondHalf, shut, .. } if shut == shut_before));
    assert!(!s.m.closing());
    assert_eq!(s.cover(), 1.0);
    s.send(Event::Watch);
    assert!(matches!(s.m.flow(), Flow::Loading { placed: false, .. }), "l'ancienne fenetre n'existe plus");
    for raw in [0.0, 0.2, 0.6, 1.0] {
        s.run(300);
        bar.push(bar_fraction(s.m.content(), raw));
    }
    assert!(bar.windows(2).all(|w| w[1] >= w[0]), "barre non monotone : {bar:?}");
    assert_eq!(bar[5], 0.5, "le lancement reprend la ou la fermeture s'est arretee");
    assert_eq!(*bar.last().unwrap(), 1.0);
    s.send(Event::WindowShown);
    assert_eq!(s.run(32), vec![Effect::PlaceGame]);
    s.send(Event::Reveal);
    assert_eq!(s.run(REVEAL_MS), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::InGame);
    // un lancement simple ensuite reprend toute la barre
    s.send(Event::BeginLaunch);
    assert_eq!(s.m.content(), Content::Launch(Bar::Full));
}

#[test]
fn fermeture_refusee_rouvre_sur_l_ancien_jeu() {
    let mut s = launched();
    s.send(Event::BeginClose);
    s.run(180_000);
    assert!(
        matches!(s.m.flow(), Flow::Closing { placed: true, .. }),
        "jamais d'ouverture ni de retour au launcher sans decision"
    );
    assert_eq!((s.cover(), s.card()), (1.0, 1.0));
    // delai depasse : le jeu reste, le rideau se rouvre sur lui
    assert_eq!(s.send(Event::CancelClose), vec![]);
    assert!(matches!(s.m.flow(), Flow::Revealing { to: View::Game, placed: true, content: Content::Wait, .. }));
    assert!(!s.m.closing());
    assert_eq!(s.run(REVEAL_MS), vec![Effect::HideCurtain], "ni Detach ni HideGame : le jeu n'est pas touche");
    assert_eq!(s.m.flow(), Flow::InGame);
    // la fin du jeu, plus tard, est alors un vrai retour au launcher
    let fx = s.send(Event::GameExited);
    assert_eq!(fx, vec![Effect::Detach, Effect::ShowCurtain { fresh: true }]);
    assert!(matches!(s.m.flow(), Flow::Switching { to: View::Launcher, placed: false, .. }));
}

#[test]
fn fermeture_abandonnee_sans_ouverture() {
    let mut s = launched();
    s.send(Event::BeginClose);
    s.run(1000);
    assert_eq!(s.send(Event::CloseAbandoned), vec![]);
    assert!(matches!(s.m.flow(), Flow::Held { to: View::Game, placed: true, .. }));
    assert_eq!(s.m.content(), Content::Wait);
    assert_eq!(s.run(3000), vec![], "le rideau reste ferme tant que l'appelant n'a pas decide");
    s.send(Event::Reveal);
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::InGame);
}

#[test]
fn jeu_plante_pendant_le_chargement() {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(1200);
    s.send(Event::WindowShown);
    s.run(800);
    assert!(matches!(s.m.flow(), Flow::Loading { placed: true, .. }));
    // le jeu meurt : sa fenetre n'existe plus (rien a cacher), retour au launcher avec l'animation du rideau
    let fx = s.send(Event::GameExited);
    assert_eq!(fx, vec![Effect::Detach, Effect::ShowCurtain { fresh: false }]);
    assert!(matches!(s.m.flow(), Flow::Switching { to: View::Launcher, placed: false, .. }));
    assert!(!s.m.attached() && !s.m.window());
    assert_eq!(s.cover(), 1.0, "les panneaux etaient fermes : ils le restent");
    s.run(16);
    assert!(matches!(s.m.flow(), Flow::Revealing { to: View::Launcher, content: Content::Wait, .. }));
    assert_eq!(s.run(REVEAL_MS), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert_eq!(s.m.cadence(), Cadence::Off, "ni animation ni jeu : plus aucun reveil");
}

#[test]
fn echec_avant_toute_fenetre_depuis_le_launcher() {
    let mut s = Sim::new();
    // le jeu se termine alors que le launcher est affiche, rideau retire : fermeture complete puis ouverture
    s.send(Event::Watch);
    assert_eq!(s.send(Event::GameExited), vec![Effect::Detach, Effect::ShowCurtain { fresh: true }]);
    assert_eq!(s.cover(), 0.0);
    s.run(400);
    assert!(matches!(s.m.flow(), Flow::Switching { .. }) && s.cover() > 0.5);
    s.run(200);
    assert!(matches!(s.m.flow(), Flow::Revealing { .. }));
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::Launcher);
}

#[test]
fn bascule_jeu_launcher_et_retour() {
    let mut s = launched();
    assert_eq!(s.send(Event::SetView(View::Game)), vec![], "deja dans le jeu");
    // vers le launcher : la fenetre du jeu n'est cachee qu'une fois les panneaux fermes
    assert_eq!(s.send(Event::SetView(View::Launcher)), vec![Effect::ShowCurtain { fresh: true }]);
    assert_eq!(s.m.view(), View::Launcher);
    assert_eq!(s.run(470), vec![]);
    assert_eq!(s.run(64), vec![Effect::HideGame]);
    assert!(matches!(s.m.flow(), Flow::Revealing { to: View::Launcher, placed: false, .. }));
    assert_eq!(s.card(), 0.0, "basculement court : panneaux seuls, pas d'ecran de chargement");
    assert_eq!(s.run(REVEAL_MS), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert!(s.m.attached(), "le jeu tourne toujours");
    assert_eq!(s.m.cadence(), Cadence::Slow);
    // retour au jeu
    assert_eq!(s.send(Event::SetView(View::Launcher)), vec![]);
    assert_eq!(s.send(Event::SetView(View::Game)), vec![Effect::ShowCurtain { fresh: true }]);
    assert_eq!(s.run(560), vec![Effect::PlaceGame]);
    assert_eq!(s.run(REVEAL_MS), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::InGame);
}

#[test]
fn bascule_pendant_une_animation_sans_saut() {
    let mut s = launched();
    // `run` verifie la continuite du niveau des panneaux a chaque battement
    s.send(Event::SetView(View::Launcher));
    s.run(260); // a mi-fermeture
    let mid = s.cover();
    assert!(mid > 0.05 && mid < 0.95);
    assert_eq!(s.send(Event::SetView(View::Game)), vec![Effect::ShowCurtain { fresh: false }]);
    assert_eq!(s.cover(), mid, "retournement en cours de fermeture : meme position");
    assert_eq!(s.m.view(), View::Game);
    // les panneaux finissent de se fermer puis se rouvrent sur le jeu, qui n'a jamais ete cache
    let fx = s.run(300);
    assert_eq!(fx, vec![]);
    assert!(matches!(s.m.flow(), Flow::Revealing { to: View::Game, placed: true, .. }));
    // retournement en cours d'OUVERTURE : les panneaux repartent de leur position
    s.run(500);
    let open = s.cover();
    assert!(open > 0.05 && open < 0.95, "{open}");
    assert_eq!(s.send(Event::SetView(View::Launcher)), vec![Effect::ShowCurtain { fresh: false }]);
    assert!((s.cover() - open).abs() < 1e-6, "pas de saut a la refermeture");
    assert_eq!(s.card(), 0.0);
    let fx = s.run(560);
    assert_eq!(fx, vec![Effect::HideGame], "cache seulement une fois les panneaux refermes");
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::Launcher);
    // rafale de clics : toujours continu, et l'etat final suit le dernier
    for i in 0..12 {
        s.send(Event::SetView(if i % 2 == 0 { View::Game } else { View::Launcher }));
        s.run(90 + i * 37);
    }
    s.run(3000);
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert!(s.at_ms() > 0);
}

#[test]
fn niveaux_continus_a_la_refermeture() {
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    // ouverture commencee a 0 (contenu visible), refermee a 500 ms
    let opening = Flow::Revealing {
        open: Open { from: t0, cover0: 1.0, card0: 1.0 },
        to: View::Game,
        placed: true,
        content: Content::Wait,
    };
    let n = Pace::Normal;
    assert_eq!(opening.levels(at(0), n), (1.0, 1.0));
    let (c170, k170) = opening.levels(at(170), n);
    assert_eq!((c170, k170), (1.0, 0.0), "le contenu est efface avant que les panneaux ne bougent");
    let (c500, _) = opening.levels(at(500), n);
    assert!(c500 > 0.3 && c500 < 0.7, "{c500}");
    assert_eq!(opening.levels(at(820), n).0, 0.0);
    let mut m = Machine { flow: opening, window: true, attached: true, closing: false, pace: n };
    m.apply(Event::BeginLaunch, at(500));
    let Flow::Loading { shut, .. } = m.flow() else { panic!("{:?}", m.flow()) };
    assert_eq!(shut, Shut { from: at(500), cover0: c500 });
    assert_eq!(m.levels(at(500)).0, c500, "la refermeture part de la position atteinte");
    // monotone jusqu'a la fermeture complete, puis le contenu revient
    let mut last = c500;
    for ms in (500..=1020).step_by(4) {
        let (c, k) = m.levels(at(ms));
        assert!(c >= last - 1e-6 && c - last < 0.03, "{last} -> {c} a {ms} ms");
        assert!(c >= 0.999 || k == 0.0, "pas de contenu sur des panneaux entrouverts");
        last = c;
    }
    assert_eq!(m.levels(at(1020)).0, 1.0);
    assert_eq!(m.levels(at(1020 + 260)).1, 1.0);
    // un basculement differe son contenu de QUICK_CARD_DELAY_MS
    let quick = Flow::Switching { shut: Shut { from: t0, cover0: 0.0 }, to: View::Game, placed: false };
    assert_eq!(quick.levels(at(520 + 1990), n), (1.0, 0.0));
    assert_eq!(quick.levels(at(520 + 2000 + 260), n), (1.0, 1.0));
}

#[test]
fn ouverture_demandee_avant_la_fermeture_complete_sans_saut() {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.run(250);
    let c = s.cover();
    assert!(c > 0.0 && c < 0.999);
    s.send(Event::Reveal);
    assert_eq!(s.cover(), c);
    s.run(REVEAL_MS); // continuite verifiee par `run`
    assert_eq!(s.m.flow(), Flow::Pending, "aucune fenetre de jeu : vue jeu demandee, rien de pose");
}

#[test]
fn panneau_refuse_hors_du_jeu() {
    let open = Event::PanelOpen { width: 380 };
    let mut s = Sim::new();
    assert_eq!(s.send(open), vec![], "launcher");
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    assert_eq!(s.send(open), vec![], "fermeture du rideau");
    s.run(1000);
    s.send(Event::WindowShown);
    s.run(100);
    assert_eq!(s.send(open), vec![], "chargement");
    s.send(Event::Reveal);
    s.run(400);
    assert_eq!(s.send(open), vec![], "ouverture du rideau");
    s.run(REVEAL_MS);
    // dans le jeu : accepte une fois
    assert_eq!(s.send(open), vec![Effect::SyncGame]);
    assert_eq!(s.m.flow(), Flow::Panel { width: 380 });
    assert_eq!(s.m.panel_width(), 380);
    assert!(s.m.in_game(), "le panneau n'enleve pas le joueur du jeu");
    assert_eq!(s.send(open), vec![], "deja ouvert");
    // fermeture : la fenetre retrouve sa surface et le premier plan
    assert_eq!(s.send(Event::PanelClose), vec![Effect::ClearRegion, Effect::FocusGame]);
    assert_eq!(s.m.flow(), Flow::InGame);
    assert_eq!(s.send(Event::PanelClose), vec![], "deja ferme");
    // pendant un basculement et sur le launcher : refuse
    s.send(Event::SetView(View::Launcher));
    assert_eq!(s.send(open), vec![]);
    s.run(2000);
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert_eq!(s.send(open), vec![]);
    assert_eq!(s.m.panel_width(), 0);
}

#[test]
fn tout_depart_du_jeu_ferme_le_panneau() {
    let open = Event::PanelOpen { width: 300 };
    for (ev, rest) in [
        (Event::SetView(View::Launcher), vec![Effect::ShowCurtain { fresh: true }]),
        (Event::SetView(View::Game), vec![]),
        (Event::BeginLaunch, vec![Effect::ShowCurtain { fresh: true }]),
        (Event::BeginClose, vec![Effect::ShowCurtain { fresh: true }]),
        (Event::GameExited, vec![Effect::Detach, Effect::ShowCurtain { fresh: true }]),
        (Event::Leave, vec![Effect::Detach, Effect::ShowCurtain { fresh: true }]),
    ] {
        let mut s = launched();
        s.send(open);
        let fx = s.send(ev);
        assert_eq!(fx[0], Effect::ClearRegion, "{ev:?}");
        assert_eq!(fx[1..], rest[..], "{ev:?}");
        assert_eq!(s.m.panel_width(), 0, "{ev:?}");
    }
}

#[test]
fn retour_au_launcher_pendant_un_chargement_puis_pret() {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(1000);
    // le joueur retourne au launcher avant que la fenetre du jeu n'existe : ouverture immediate (rien a cacher)
    s.send(Event::SetView(View::Launcher));
    s.run(16);
    assert!(matches!(s.m.flow(), Flow::Revealing { to: View::Launcher, .. }));
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::Launcher);
    // la fenetre apparait en arriere-plan : rien ne bouge
    s.send(Event::WindowShown);
    assert_eq!(s.run(500), vec![]);
    // le jeu annonce qu'il est pret alors que le launcher est affiche : rien ne bouge non plus
    assert_eq!(s.send(Event::Reveal), vec![]);
    assert_eq!(s.m.flow(), Flow::Launcher);
    // retour au jeu : pose sous les panneaux, ouverture automatique
    s.send(Event::SetView(View::Game));
    assert_eq!(s.run(560), vec![Effect::PlaceGame]);
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::InGame);
}

#[test]
fn vue_jeu_sans_fenetre_puis_pret() {
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(1000);
    s.send(Event::SetView(View::Launcher));
    s.run(100);
    // retour vers le jeu alors que sa fenetre n'existe pas encore : les panneaux se rouvrent, rien n'est pose
    s.send(Event::SetView(View::Game));
    s.run(2000);
    assert_eq!(s.m.flow(), Flow::Pending);
    assert_eq!(s.m.view(), View::Game);
    assert!(!s.m.in_game());
    s.send(Event::WindowShown);
    assert_eq!(s.run(1000), vec![], "la fenetre attend hors ecran que le jeu soit pret");
    // pret : la fenetre est posee directement, sans rideau
    assert_eq!(s.send(Event::Reveal), vec![Effect::PlaceGame]);
    assert_eq!(s.m.flow(), Flow::InGame);
}

#[test]
fn ouverture_ignoree_pendant_un_basculement() {
    let mut s = launched();
    s.send(Event::SetView(View::Launcher));
    s.run(100);
    assert_eq!(s.send(Event::Reveal), vec![]);
    assert!(
        matches!(s.m.flow(), Flow::Switching { to: View::Launcher, placed: true, .. }),
        "le basculement va a son terme"
    );
    assert_eq!(s.run(480), vec![Effect::HideGame]);
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::Launcher);
}

#[test]
fn bascule_pendant_la_fermeture_de_l_ancien_jeu() {
    let mut s = launched();
    s.send(Event::BeginClose);
    s.run(1000);
    // le joueur retourne au launcher : la fermeture propre continue derriere
    s.send(Event::SetView(View::Launcher));
    assert!(s.m.closing());
    assert_eq!(s.m.content(), Content::Wait);
    assert_eq!(s.run(16), vec![Effect::HideGame]);
    // l'ancien jeu s'arrete pendant l'ouverture : toujours pas un retour au launcher « de fin de jeu »
    assert_eq!(s.send(Event::GameExited), vec![Effect::CloseBarDone]);
    // le lancement suivant prend la seconde moitie et referme depuis la position atteinte
    s.run(400);
    let c = s.cover();
    s.send(Event::BeginLaunch);
    assert!(matches!(s.m.flow(), Flow::Loading { bar: Bar::SecondHalf, .. }));
    assert!((s.cover() - c).abs() < 1e-6);
    // une ouverture arrivee a son terme oublie la fermeture propre
    let mut s = launched();
    s.send(Event::BeginClose);
    s.run(1000);
    s.send(Event::SetView(View::Launcher));
    s.run(2000);
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert!(!s.m.closing());
    assert_eq!(s.send(Event::GameExited)[0], Effect::Detach);
}

#[test]
fn rideau_tenu_a_la_main() {
    let mut s = launched();
    assert_eq!(s.send(Event::Hold), vec![Effect::ShowCurtain { fresh: true }]);
    assert!(matches!(s.m.flow(), Flow::Held { to: View::Game, placed: true, .. }));
    s.run(5000);
    assert!(matches!(s.m.flow(), Flow::Held { .. }), "jamais d'ouverture automatique");
    assert_eq!(s.send(Event::Hold), vec![Effect::ShowCurtain { fresh: false }]);
    s.send(Event::Reveal);
    s.run(REVEAL_MS);
    assert_eq!(s.m.flow(), Flow::InGame);
    // tenir le rideau pendant un chargement ne change pas d'etat
    s.send(Event::BeginLaunch);
    let before = s.m.flow();
    s.send(Event::Hold);
    assert_eq!(s.m.flow(), before);
}

#[test]
fn cadence_du_minuteur() {
    let mut s = Sim::new();
    let cadence = |s: &mut Sim| {
        s.now += Duration::from_millis(16);
        *s.m.apply(Event::Tick, s.now).last().unwrap()
    };
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Off));
    s.send(Event::Watch);
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Slow));
    s.send(Event::BeginLaunch);
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Fast));
    s.send(Event::Reveal);
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Fast));
    s.run(REVEAL_MS);
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Slow));
    s.send(Event::Leave);
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Fast));
    s.run(3000);
    assert_eq!(cadence(&mut s), Effect::Timer(Cadence::Off));
}

#[test]
fn step_ne_modifie_pas_l_original() {
    let m = Machine::new();
    let now = Instant::now();
    let (n, fx) = m.step(Event::BeginLaunch, now);
    assert_eq!(m.flow(), Flow::Launcher);
    assert!(matches!(n.flow(), Flow::Loading { .. }));
    assert_eq!(fx, vec![Effect::ShowCurtain { fresh: true }]);
}

/// Battements de 16 ms pendant `ms` millisecondes, SANS le controle de continuite de `run` (en mouvement reduit les panneaux
/// sautent, c'est voulu) ; verifie a chaque battement que les panneaux sont soit ouverts soit fermes, jamais entre les deux.
fn run_calm(s: &mut Sim, ms: u64) -> Vec<Effect> {
    let end = s.now + Duration::from_millis(ms);
    let mut all = Vec::new();
    while s.now < end {
        s.now = (s.now + Duration::from_millis(16)).min(end);
        let fx = s.m.apply(Event::Tick, s.now);
        let c = s.cover();
        assert!(c == 0.0 || c == 1.0, "glissement en mouvement reduit : {c} ({:?})", s.m.flow());
        all.extend(fx.into_iter().filter(|e| !matches!(e, Effect::Timer(_))));
    }
    all
}

#[test]
fn mouvement_reduit_sans_glissement() {
    assert_eq!((Pace::Calm.close_ms(), Pace::Calm.open_ms()), (0.0, 0.0));
    assert_eq!((Pace::Normal.close_ms(), Pace::Normal.open_ms()), (CLOSE_MS, OPEN_MS));
    let mut s = Sim::new();
    assert!(!s.m.calm());
    s.m.set_calm(true);
    assert!(s.m.calm());
    // lancement : panneaux poses d'un bloc, des l'instant du `begin`
    assert_eq!(s.send(Event::BeginLaunch), vec![Effect::ShowCurtain { fresh: true }]);
    assert_eq!(s.cover(), 1.0);
    s.send(Event::Watch);
    s.send(Event::WindowShown);
    assert_eq!(run_calm(&mut s, 16), vec![Effect::PlaceGame], "panneaux deja fermes : pose au premier battement");
    run_calm(&mut s, 300);
    assert_eq!(s.card(), 1.0, "le contenu apparait toujours en fondu");
    assert_eq!(run_calm(&mut s, 3000), vec![], "jamais d'ouverture sans `reveal`");
    // ouverture : le contenu s'efface (fondu), puis les panneaux sont retires d'un bloc
    s.send(Event::Reveal);
    assert_eq!(run_calm(&mut s, 160), vec![]);
    assert_eq!(s.cover(), 1.0);
    assert_eq!(run_calm(&mut s, 32), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::InGame);
    assert_eq!(s.cover(), 0.0);
    // basculement : la fenetre du jeu est retiree sous des panneaux FERMES, qui le restent le temps du delai d'ouverture
    assert_eq!(s.send(Event::SetView(View::Launcher)), vec![Effect::ShowCurtain { fresh: true }]);
    assert_eq!(s.cover(), 1.0);
    assert_eq!(run_calm(&mut s, 16), vec![Effect::HideGame]);
    assert_eq!(s.cover(), 1.0, "le retrait est cache : panneaux encore fermes");
    assert_eq!(run_calm(&mut s, 200), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::Launcher);
    s.send(Event::SetView(View::Game));
    assert_eq!(run_calm(&mut s, 16), vec![Effect::PlaceGame]);
    assert_eq!(run_calm(&mut s, 200), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::InGame);
    // retour au mouvement normal : les panneaux glissent a nouveau (continuite verifiee par `run`)
    s.m.set_calm(false);
    s.send(Event::SetView(View::Launcher));
    s.run(260);
    assert!(s.cover() > 0.05 && s.cover() < 0.95);
}

#[test]
fn mouvement_reduit_niveaux() {
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let shut = Flow::Loading { shut: Shut { from: t0, cover0: 0.0 }, placed: false, bar: Bar::Full };
    assert_eq!(shut.levels(at(0), Pace::Calm), (1.0, 0.0));
    assert!(shut.covered(at(0), Pace::Calm));
    assert!(!shut.covered(at(0), Pace::Normal));
    assert_eq!(shut.levels(at(260), Pace::Calm), (1.0, 1.0));
    let open = Flow::Revealing {
        open: Open { from: t0, cover0: 1.0, card0: 1.0 },
        to: View::Game,
        placed: true,
        content: Content::Wait,
    };
    assert_eq!(open.levels(at(0), Pace::Calm), (1.0, 1.0));
    assert_eq!(open.levels(at(169), Pace::Calm).0, 1.0);
    assert_eq!(open.levels(at(170), Pace::Calm), (0.0, 0.0));
}

#[test]
fn repli_pendant_un_chargement() {
    // aucune fenetre : le rideau, ferme sur le launcher, se rouvre sur lui
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(5000);
    assert_eq!(s.send(Event::Leave), vec![Effect::Detach, Effect::ShowCurtain { fresh: false }]);
    assert!(!s.m.attached() && !s.m.window());
    assert_eq!(s.cover(), 1.0);
    s.run(16);
    assert!(matches!(s.m.flow(), Flow::Revealing { to: View::Launcher, placed: false, .. }));
    assert_eq!(s.run(REVEAL_MS), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert_eq!(s.m.cadence(), Cadence::Off);
    // fenetre deja posee sous le rideau : la machine ne demande NI de la cacher NI de la poser (la couche systeme la rend)
    let mut s = Sim::new();
    s.send(Event::BeginLaunch);
    s.send(Event::Watch);
    s.run(1000);
    s.send(Event::WindowShown);
    s.run(500);
    assert!(matches!(s.m.flow(), Flow::Loading { placed: true, .. }));
    assert_eq!(s.send(Event::Leave), vec![Effect::Detach, Effect::ShowCurtain { fresh: false }]);
    assert_eq!(s.run(3000), vec![Effect::HideCurtain]);
    assert_eq!(s.m.flow(), Flow::Launcher);
    // le jeu rendu annonce plus tard qu'il est pret : rien ne bouge
    assert_eq!(s.send(Event::WindowShown), vec![]);
    assert_eq!(s.send(Event::Reveal), vec![]);
    assert_eq!(s.run(1000), vec![]);
    assert_eq!(s.m.flow(), Flow::Launcher);
}

#[test]
fn repli_depuis_le_jeu_puis_nouveau_lancement() {
    // `release` en plein jeu, panneau ouvert : decoupe retiree, panneaux fermes puis rouverts sur le launcher
    let mut s = launched();
    s.send(Event::PanelOpen { width: 380 });
    assert_eq!(s.send(Event::Leave), vec![Effect::ClearRegion, Effect::Detach, Effect::ShowCurtain { fresh: true }]);
    assert!(matches!(s.m.flow(), Flow::Switching { to: View::Launcher, placed: false, .. }));
    assert_eq!(s.run(3000), vec![Effect::HideCurtain], "jamais HideGame : la fenetre rendue reste visible");
    assert_eq!(s.m.flow(), Flow::Launcher);
    // le lancement suivant repart de zero, sur toute la barre
    assert_eq!(s.send(Event::BeginLaunch), vec![Effect::ShowCurtain { fresh: true }]);
    assert_eq!(s.m.content(), Content::Launch(Bar::Full));
    s.send(Event::Watch);
    s.run(1000);
    s.send(Event::WindowShown);
    assert_eq!(s.run(32), vec![Effect::PlaceGame]);
    // repli pendant la fermeture propre de l'ancien jeu (changement de modpack) : la fermeture est oubliee
    let mut s = launched();
    s.send(Event::BeginClose);
    s.run(1000);
    assert_eq!(s.send(Event::Leave), vec![Effect::Detach, Effect::ShowCurtain { fresh: false }]);
    assert!(!s.m.closing());
    s.run(3000);
    assert_eq!(s.m.flow(), Flow::Launcher);
}

#[test]
fn avancement_de_la_barre() {
    assert_eq!(bar_fraction(Content::Wait, 0.2), 1.0);
    assert_eq!(bar_fraction(Content::Close, 1.0), 0.5);
    assert_eq!(bar_fraction(Content::Launch(Bar::Full), 0.4), 0.4);
    assert_eq!(bar_fraction(Content::Launch(Bar::SecondHalf), 0.0), 0.5);
    assert_eq!(bar_fraction(Content::Launch(Bar::SecondHalf), 1.0), 1.0);
}
