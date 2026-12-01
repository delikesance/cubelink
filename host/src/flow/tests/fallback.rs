//! Repli et avancement de la barre.

use super::*;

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
