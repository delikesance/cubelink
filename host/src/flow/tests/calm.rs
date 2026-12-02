//! Rideau tenu, cadence et mouvement réduit.

use super::*;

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
