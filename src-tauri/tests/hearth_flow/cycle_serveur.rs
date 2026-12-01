//! Cycle de vie du serveur : points de reprise, inactivité, arrêt de la machine, plantage.

use crate::common::wait_for;
use crate::partie_mal_terminee::{orphan_files, SENTINELLE};
use crate::support::*;
use core_lib::types::HearthStateKind;
use cubelink_app::hearth::{StopMode, Timings};
use p2p_lib::hearth::model::GroupId;
use p2p_lib::hearth::version::VersionKind;
use std::time::Duration;

pub(crate) const JOINED: &str = "[12:00:00] [Server thread/INFO]: Steve joined the game";
pub(crate) const LEFT: &str = "[12:05:00] [Server thread/INFO]: Steve left the game";

pub(crate) fn timings(checkpoint_ms: u64, idle_stop_ms: u64) -> Timings {
    Timings {
        checkpoint: Duration::from_millis(checkpoint_ms),
        idle_stop: Duration::from_millis(idle_stop_ms),
        idle_poll: Duration::from_millis(100),
        round_hello: TEST_PEER_WAIT,
        claim: TEST_PEER_WAIT,
        broadcast: TEST_PEER_WAIT,
    }
}

pub(crate) fn on_line_of(a: &Peer) -> core_lib::hearth::server::LineSink {
    a.runner.specs.lock().unwrap()[0].on_line.clone()
}

pub(crate) fn world_file(a: &Peer, name: &str, contents: &str) {
    std::fs::write(a.runner.specs.lock().unwrap()[0].dir.join("world").join(name), contents).unwrap();
}

/// Serveur sans joueur : aucun point de reprise n'est publié (ticket #94), mais un appel direct reste possible.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serveur_vide_ne_publie_aucun_point_de_reprise() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let a = &peers[0];
    a.rt().set_timings(timings(150, 3_600_000));
    a.node.st.hearth_play(&id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(a.rt().head(&g).is_none(), "aucun joueur : aucune version");
    assert!(!a.runner.calls.lock().unwrap().contains(&"save-off"), "le serveur n'est même pas mis en pause");
    // Un appel direct force le point (le monde est nouveau : une version).
    let host = a.rt().active(&g).unwrap();
    let v = a.rt().checkpoint(&host).await.unwrap().expect("monde nouveau : une version");
    assert_eq!(v.header.kind, VersionKind::Checkpoint);
    for p in &peers {
        p.stop().await;
    }
}

/// Un joueur entré puis sorti entre deux points compte ; un monde identique à la tête ne produit pas de version, et
/// `save-on` est quand même envoyé ; sans nouveau joueur, plus de point.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn point_de_reprise_seulement_si_joueur_et_monde_change() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let a = &peers[0];
    a.rt().set_timings(timings(1500, 3_600_000));
    a.node.st.hearth_play(&id).await.unwrap();
    // Entré puis sorti avant le premier point : il compte.
    let on_line = on_line_of(a);
    on_line(JOINED);
    world_file(a, "region-1.mca", "un");
    on_line(LEFT);
    wait_for("premier point de reprise", 30, || a.rt().head(&g).is_some()).await;
    let v1 = a.rt().head(&g).unwrap();
    assert_eq!(v1.header.kind, VersionKind::Checkpoint);
    assert_eq!(v1.header.number, 1);
    // Personne depuis : plusieurs tours sans rien publier, même si le monde change.
    world_file(a, "region-2.mca", "deux");
    tokio::time::sleep(Duration::from_millis(4000)).await;
    assert_eq!(a.rt().head(&g).unwrap().id(), v1.id(), "aucun joueur depuis le dernier point : rien");
    // Un joueur revient mais le monde ne bouge pas par rapport à la tête : rien non plus, et save-on est bien envoyé.
    let host = a.rt().active(&g).unwrap();
    a.rt().checkpoint(&host).await.unwrap().expect("region-2 est nouveau");
    let v2 = a.rt().head(&g).unwrap();
    assert_eq!(v2.header.number, 2);
    let (offs, ons) = {
        let c = a.runner.calls.lock().unwrap();
        (c.iter().filter(|c| **c == "save-off").count(), c.iter().filter(|c| **c == "save-on").count())
    };
    assert_eq!(offs, ons, "chaque save-off est suivi d'un save-on");
    on_line(JOINED);
    tokio::time::sleep(Duration::from_millis(4000)).await;
    assert_eq!(a.rt().head(&g).unwrap().id(), v2.id(), "monde identique à la tête : aucune version");
    let ons_after = a.runner.calls.lock().unwrap().iter().filter(|c| **c == "save-on").count();
    assert!(ons_after > ons, "le point a bien eu lieu (save-on), sans publier");
    assert!(a.runner.calls.lock().unwrap().iter().filter(|c| **c == "save-off").count() == ons_after);
    // Joueur resté connecté et monde changé : un point de plus.
    world_file(a, "region-3.mca", "trois");
    wait_for("point de reprise avec joueur", 30, || a.rt().head(&g).is_some_and(|h| h.header.number == 3)).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Serveur vide trop longtemps (même avec « garder ouvert ») : il s'arrête, la session est publiée, le partage fermé et le
/// bail relâché. Un joueur connecté empêche l'arrêt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serveur_vide_s_arrete_apres_l_inactivite() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.rt().set_timings(timings(3_600_000, 2000));
    a.rt().set_keep_background(&g, true);
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    on_line_of(a)(JOINED);
    world_file(a, "region-jouee.mca", "jouée");
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(a.rt().active(&g).is_some(), "un joueur est connecté : le serveur reste");
    on_line_of(a)(LEFT);
    wait_for("serveur arrêté après inactivité", 30, || a.rt().active(&g).is_none()).await;
    wait_for("partage fermé", 30, || !a.node.st.access.serving_group()).await;
    assert_ne!(a.state_of(&g), HearthStateKind::Hosting);
    let calls = a.runner.calls.lock().unwrap().clone();
    assert_eq!(calls.iter().filter(|c| **c == "stop").count(), 1, "un seul arrêt : {calls:?}");
    let s = a.rt().head(&g).expect("la session est publiée");
    assert_eq!(s.header.kind, VersionKind::Session);
    assert!(!a.rt().has_session_marker(&g), "la session publiée efface le marqueur");
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Personne n'est jamais entré : arrêt sans rien publier, marqueur effacé, partage fermé.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serveur_jamais_rejoint_s_arrete_sans_version() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.rt().set_timings(timings(3_600_000, 1500));
    a.node.st.hearth_play(&id).await.unwrap();
    assert!(a.rt().has_session_marker(&g));
    wait_for("serveur arrêté", 30, || a.rt().active(&g).is_none()).await;
    wait_for("partage fermé", 30, || !a.node.st.access.serving_group()).await;
    assert_eq!(a.runner.calls.lock().unwrap().clone(), ["start", "stop"], "rien à publier : pas de save-all");
    assert!(a.rt().head(&g).is_none(), "aucune version publiée");
    assert!(!a.rt().has_session_marker(&g));
    assert_ne!(a.state_of(&g), HearthStateKind::Hosting);
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Alice et Bob, la n° 1 complète chez les deux, Alice héberge (Bob en ligne). `log` : ce que le serveur d'Alice écrit.
pub(crate) async fn alice_heberge_avec_bob(
    log: &[&str],
) -> (Vec<Peer>, GroupId, String, p2p_lib::hearth::version::SignedVersion) {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    let d1 = a.dir.path().join("monde-1");
    small_world(&d1, "monde n° 1");
    let v1 = a.rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("n° 1 complète chez Bob", 40, || {
        b.rt().head(&g).is_some_and(|h| h.id() == v1.id() && b.rt().world_complete(&h))
    })
    .await;
    *a.runner.log.lock().unwrap() = log.iter().map(|l| (*l).to_string()).collect();
    a.rt().probe_all().await;
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    wait_for("Bob voit la partie d'Alice", 20, || b.state_of(&g) == HearthStateKind::Hosted).await;
    (peers, g, id, v1)
}

/// La machine s'éteint (fin de session, SIGTERM) pendant qu'un joueur est là : annonce aux joueurs, `stop`, aucune publication
/// (la tête et la file d'envoi ne bougent pas), le marqueur de session reste, le bail est relâché (Bob ne voit plus la partie,
/// sans plantage annoncé). Deux arrêts simultanés (deux signaux) n'arrêtent qu'une fois. Au « Jouer » suivant, le monde non
/// publié est mis de côté au lieu d'être écrasé (ticket n° 109, docs/hearth.md § 7.3).
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn arret_de_la_machine_ne_publie_rien_garde_le_monde_et_relache_le_bail() {
    let (peers, g, id, v1) = alice_heberge_avec_bob(&[]).await;
    let (a, b) = (&peers[0], &peers[1]);
    on_line_of(a)(JOINED);
    std::fs::write(a.rt().server_dir(&g).join("world/region-jouee.mca"), SENTINELLE).unwrap();
    let (heads_before, outbox_before) = (a.rt().heads_of(&g).unwrap().len(), a.rt().pending_outbox());

    tokio::join!(
        a.node.st.hearth_stop_all_with(StopMode::Shutdown),
        a.node.st.hearth_stop_all_with(StopMode::Shutdown)
    );

    assert_eq!(
        a.runner.calls.lock().unwrap().clone(),
        ["start", "say", "stop"],
        "annonce puis un seul arrêt, pas de save-all"
    );
    assert!(a.rt().active(&g).is_none());
    assert_eq!(a.rt().head(&g).unwrap().id(), v1.id(), "la tête n'a pas bougé");
    assert_eq!(
        (a.rt().heads_of(&g).unwrap().len(), a.rt().pending_outbox()),
        (heads_before, outbox_before),
        "rien n'est publié"
    );
    assert!(a.rt().has_session_marker(&g), "le marqueur reste : le monde n'est pas publié");
    assert!(a.rt().card(&g).unwrap().crash.is_none());
    assert_ne!(a.state_of(&g), HearthStateKind::Hosting);

    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    wait_for("Bob ne voit plus la partie", 20, || b.state_of(&g) != HearthStateKind::Hosted).await;
    assert!(b.rt().card(&g).unwrap().crash.is_none(), "un arrêt de la machine n'est pas un plantage");
    assert_eq!(b.rt().head(&g).unwrap().id(), v1.id());

    // Le monde n'est pas perdu : le prochain « Jouer » le met de côté (l'hôte choisit ensuite de le publier ou de le jeter).
    a.rt().probe_all().await;
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(orphan_files(a, &g).len(), 1);
    assert!(orphan_files(a, &g)[0].iter().any(|(n, c)| n == "region-jouee.mca" && c == SENTINELLE));
    for p in &peers {
        p.stop().await;
    }
}

/// Arrêt de la machine alors que personne n'est jamais entré : rien à garder (marqueur effacé), pas d'annonce.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn arret_de_la_machine_sans_joueur_ne_garde_rien() {
    let (peers, g, _id, v1) = alice_heberge_avec_bob(&[]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.node.st.hearth_stop_all_with(StopMode::Shutdown).await;
    assert_eq!(a.runner.calls.lock().unwrap().clone(), ["start", "stop"]);
    assert!(!a.rt().has_session_marker(&g));
    assert_eq!(a.rt().head(&g).unwrap().id(), v1.id());
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Le serveur meurt seul avec un code d'erreur : rien n'est publié (la tête et la file d'envoi ne bougent pas), le monde est
/// mis de côté chez l'hôte, le bail est relâché avec `Crashed` et Bob voit le mod probable (ticket n° 98). L'hôte peut
/// ensuite publier cette partie comme une branche, qui ne devient pas la tête toute seule.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn plantage_du_serveur_ne_publie_rien_et_previent_les_autres() {
    let (peers, g, id, v1) = alice_heberge_avec_bob(&[
        "[12:00:00] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.0",
        "[12:03:10] [Server thread/ERROR]: Mod 'Sodium' (sodium) 0.5.8 a planté pendant le tick",
    ])
    .await;
    let (a, b) = (&peers[0], &peers[1]);
    on_line_of(a)(JOINED);
    std::fs::write(a.rt().server_dir(&g).join("world/region-jouee.mca"), SENTINELLE).unwrap();
    let (heads_before, outbox_before) = (a.rt().heads_of(&g).unwrap().len(), a.rt().pending_outbox());

    a.runner.die(1);
    // L'état quitte `Hosting` dès le début de la fin de partie : on attend que le monde planté soit mis de côté.
    wait_for("monde planté mis de côté", 30, || a.rt().card(&g).unwrap().orphans == 1).await;
    wait_for("plantage retenu", 30, || a.rt().card(&g).unwrap().crash.is_some()).await;
    assert_eq!(a.rt().head(&g).unwrap().id(), v1.id(), "la tête n'a pas bougé");
    assert_eq!(
        (a.rt().heads_of(&g).unwrap().len(), a.rt().pending_outbox()),
        (heads_before, outbox_before),
        "rien n'est publié"
    );
    assert!(a.rt().active(&g).is_none());

    // Le monde planté est gardé de côté chez l'hôte, intact.
    assert!(!a.rt().has_session_marker(&g));
    assert_eq!(orphan_files(a, &g).len(), 1);
    assert!(orphan_files(a, &g)[0].iter().any(|(n, c)| n == "region-jouee.mca" && c == SENTINELLE));
    let ca = a.rt().card(&g).unwrap();
    assert_eq!((ca.state, ca.orphans), (HearthStateKind::Idle, 1));
    assert_eq!(ca.crash.as_ref().unwrap().mod_hint.as_deref(), Some("Sodium (sodium)"));

    // Bob : le bail est libéré, le plantage est annoncé avec le mod probable.
    wait_for("plantage chez Bob", 20, || b.rt().card(&g).unwrap().crash.is_some()).await;
    let cb = b.rt().card(&g).unwrap();
    let crash = cb.crash.unwrap();
    assert_eq!(cb.state, HearthStateKind::Idle);
    assert_eq!((crash.host.public_key, crash.mod_hint.as_deref()), (a.node.key(), Some("Sodium (sodium)")));
    assert_eq!(b.rt().head(&g).unwrap().id(), v1.id());

    // Le monde mis de côté ne se publie que sur le choix de l'hôte : une Session enfant de la n° 1 (la tête n'a pas avancé
    // entre-temps, donc elle la prolonge ; si le groupe avait avancé, ce serait une fourche, voir `partie_mal_terminee_*`).
    let oid = a.node.st.hearth.detail(&g).unwrap().orphans[0].id.clone();
    a.node.st.hearth_orphan_publish(&id, &oid).await.unwrap();
    assert_eq!(orphan_files(a, &g).len(), 0);
    let head = a.rt().head(&g).unwrap();
    assert_eq!((head.header.kind, head.header.parent, head.header.number), (VersionKind::Session, Some(v1.id()), 2));
    for p in &peers {
        p.stop().await;
    }
}

/// Un plantage sans mod identifiable dit « cause inconnue » ; le prochain serveur efface l'annonce, et une fin propre
/// ensuite publie comme avant.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn plantage_sans_mod_connu_puis_nouvelle_partie_publiee() {
    let (peers, g, id, v1) =
        alice_heberge_avec_bob(&["[12:00:00] [Server thread/ERROR]: Exception in server tick loop"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.runner.die(-1);
    wait_for("serveur d'Alice arrêté", 30, || a.state_of(&g) != HearthStateKind::Hosting).await;
    wait_for("plantage chez Bob", 20, || b.rt().card(&g).unwrap().crash.is_some()).await;
    // Personne n'est jamais entré : pas de « fin de partie non publiée » à gérer chez l'hôte.
    wait_for("marqueur retiré", 30, || !a.rt().has_session_marker(&g)).await;
    assert_eq!(a.rt().card(&g).unwrap().orphans, 0);
    assert_eq!(b.rt().card(&g).unwrap().crash.unwrap().mod_hint, None);
    assert_eq!(a.rt().head(&g).unwrap().id(), v1.id());

    // Nouvelle partie chez Alice : l'annonce disparaît, la fin propre publie une Session.
    a.rt().probe_all().await;
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    assert!(a.rt().card(&g).unwrap().crash.is_none());
    wait_for("Bob voit la partie", 20, || b.state_of(&g) == HearthStateKind::Hosted).await;
    assert!(b.rt().card(&g).unwrap().crash.is_none());
    a.close_game();
    wait_for("serveur d'Alice arrêté", 30, || a.state_of(&g) != HearthStateKind::Hosting).await;
    wait_for("monde publié", 30, || !a.rt().has_session_marker(&g)).await;
    assert!(a.rt().card(&g).unwrap().crash.is_none());
    let head = a.rt().head(&g).unwrap();
    assert_eq!((head.header.kind, head.header.parent), (VersionKind::Session, Some(v1.id())));
    for p in &peers {
        p.stop().await;
    }
}

/// Code 0 sans arrêt demandé (un `/stop` tapé dans la console du serveur) : fin propre, le monde est publié et le bail
/// relâché avec `Stopped`, comme avant.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn serveur_arrete_proprement_de_lui_meme_publie_la_session() {
    let (peers, g, _id, v1) = alice_heberge_avec_bob(&[]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.runner.die(0);
    wait_for("serveur d'Alice arrêté", 30, || a.state_of(&g) != HearthStateKind::Hosting).await;
    wait_for("monde publié", 30, || !a.rt().has_session_marker(&g)).await;
    let head = a.rt().head(&g).unwrap();
    assert_eq!((head.header.kind, head.header.parent), (VersionKind::Session, Some(v1.id())));
    assert_eq!(a.rt().card(&g).unwrap().orphans, 0);
    wait_for("version 2 chez Bob", 40, || {
        b.rt().head(&g).is_some_and(|h| h.header.number == 2 && b.rt().world_complete(&h))
    })
    .await;
    assert!(b.rt().card(&g).unwrap().crash.is_none());
    for p in &peers {
        p.stop().await;
    }
}
