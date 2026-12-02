//! Bascules jeu / launcher.

use super::*;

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
