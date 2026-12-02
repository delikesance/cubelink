//! Lancement, changement de modpack, fermeture refusée.

use super::*;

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
    depart_du_lancement(&mut s);
    fenetre_posee_sous_les_panneaux(&mut s);
    rideau_tenu_pendant_le_chargement(&mut s);
    ouverture_une_fois_pret(&mut s);
}

fn depart_du_lancement(s: &mut Sim) {
    assert_eq!(s.m.flow(), Flow::Launcher);
    assert_eq!(s.m.cadence(), Cadence::Off);
    // debut : les panneaux partent de zero, toute la barre est au lancement
    assert_eq!(s.send(Event::BeginLaunch), vec![Effect::ShowCurtain { fresh: true }]);
    assert!(matches!(s.m.flow(), Flow::Loading { placed: false, bar: Bar::Full, .. }));
    assert_eq!(s.m.view(), View::Game);
    assert_eq!(s.m.content(), Content::Launch(Bar::Full));
    assert_eq!(s.cover(), 0.0);
    assert_eq!(s.send(Event::Watch), vec![]);
}

fn fenetre_posee_sous_les_panneaux(s: &mut Sim) {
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
}

fn rideau_tenu_pendant_le_chargement(s: &mut Sim) {
    // le rideau ne s'ouvre jamais tout seul pendant un chargement
    assert_eq!(s.run(5000), vec![]);
    assert!(matches!(s.m.flow(), Flow::Loading { .. }));
}

fn ouverture_une_fois_pret(s: &mut Sim) {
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
    let mut bar = fermeture_de_l_ancien_jeu(&mut s);
    lancement_du_nouveau_jeu(&mut s, &mut bar);
    reouverture_apres_le_changement(&mut s);
}

fn fermeture_de_l_ancien_jeu(s: &mut Sim) -> Vec<f32> {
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
    bar
}

fn lancement_du_nouveau_jeu(s: &mut Sim, bar: &mut Vec<f32>) {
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
}

fn reouverture_apres_le_changement(s: &mut Sim) {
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
