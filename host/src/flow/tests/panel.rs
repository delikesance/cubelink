//! Panneau « en jeu » et retours en arrière.

use super::*;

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
