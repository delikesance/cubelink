//! Candidats simultanés, veille, bail concurrent et mises à jour.

use crate::common::wait_for;
use crate::support::*;
use core_lib::types::HearthStateKind;
use cubelink_app::hearth::RenewTick;
use cubelink_app::state::lock;
use p2p_lib::hearth::lease::{Lease, ManualClock};
use p2p_lib::hearth::model::GroupId;
use p2p_lib::hearth::proto::HearthDelegate;
use p2p_lib::hearth::version::VersionKind;
use std::sync::Arc;
use std::time::Duration;

/// Deux membres lancent « Jouer » en même temps : la prise du bail en deux phases n'en laisse héberger qu'un seul, l'autre
/// cède (il rejoint, ou il est invité à réessayer). Un seul serveur démarre.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn deux_candidats_simultanes_un_seul_heberge() {
    let (peers, g, id) = group_of(&["Alice", "Bob", "Chloe"]).await;
    let (a, b, c) = (&peers[0], &peers[1], &peers[2]);
    let (ra, rb) = tokio::join!(a.node.st.hearth_play(&id), b.node.st.hearth_play(&id));
    // Celui qui a cédé peut avoir reçu une erreur (« réessaie »), jamais celle d'un second serveur.
    for r in [&ra, &rb] {
        if let Err(e) = r {
            assert!(
                e.contains("démarre déjà") || e.contains("confirm_host|best_effort|") || e.contains("réessaie"),
                "refus inattendu d'un candidat : {e}"
            );
        }
    }
    let started = |p: &Peer| p.runner.calls.lock().unwrap().iter().filter(|c| **c == "start").count();
    assert_eq!(started(a) + started(b), 1, "un seul serveur démarre");
    let (host, loser) = if started(a) == 1 { (a, b) } else { (b, a) };
    assert_eq!(host.state_of(&g), HearthStateKind::Hosting);
    // Le perdant n'héberge pas ; s'il a reçu une erreur, un second clic le fait rejoindre l'hôte.
    assert_ne!(loser.state_of(&g), HearthStateKind::Hosting);
    if loser.launcher.launched.lock().unwrap().is_empty() {
        loser.rt().probe_all().await;
        loser.node.st.hearth_play(&id).await.unwrap();
    }
    assert_eq!(started(loser), 0, "le perdant ne démarre aucun serveur");
    assert_eq!(loser.launcher.launched.lock().unwrap().len(), 1, "le perdant rejoint la partie de l'hôte");
    // Le témoin voit une seule partie, celle de l'hôte.
    c.rt().probe_all().await;
    assert_eq!(c.state_of(&g), HearthStateKind::Hosted);
    assert_eq!(c.rt().card(&g).unwrap().host.as_ref().unwrap().public_key, host.node.key());
    for p in &peers {
        p.stop().await;
    }
}

/// Auto-exclusion après veille, avec des horloges simulées : l'hôte qui se réveille ne renouvelle pas son bail ; une ronde
/// `Hello` décide. Rien ne contredit : il reprend avec un nouveau `lease_id`. Un membre a une version plus récente : il
/// s'arrête (`save-all flush`, `stop`), publie sa session comme branche et relâche son bail.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_exclusion_apres_veille() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    let clock = Arc::new(ManualClock::default());
    a.rt().set_clock(clock.clone());
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    let host = a.rt().active(&g).expect("serveur d'Alice");
    let first = lock(&host.lease).clone();
    assert!(first.verify(), "le bail du serveur est signé");

    // Renouvellement normal : trente secondes sur les deux horloges.
    clock.advance(Duration::from_secs(30));
    assert_eq!(a.rt().renew_tick(&host).await, RenewTick::Renewed);
    assert_eq!(lock(&host.lease).seq, first.seq + 1);
    assert_eq!(lock(&host.lease).lease_id, first.lease_id);

    // Veille d'un quart d'heure (l'horloge monotone ne l'a pas comptée) : pas de renouvellement ; personne ne contredit,
    // reprise avec un nouveau lease_id.
    clock.advance_wall(Duration::from_secs(900));
    assert_eq!(a.rt().renew_tick(&host).await, RenewTick::Resumed);
    let resumed = lock(&host.lease).clone();
    assert_ne!(resumed.lease_id, first.lease_id);
    assert_eq!(resumed.seq, 1);
    assert!(resumed.verify());
    wait_for("nouvelle partie chez Bob", 20, || {
        b.rt().lease_of_holder(&g, &a.key()).is_some_and(|l| l.lease_id == resumed.lease_id)
    })
    .await;
    assert_eq!(b.state_of(&g), HearthStateKind::Hosted);

    // Deuxième veille : pendant ce temps Bob a publié une version plus récente. L'hôte s'arrête et publie sa session
    // comme branche, sans bail.
    let dir = b.dir.path().join("monde-de-bob");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.dat"), "monde de Bob").unwrap();
    b.rt().publish_version(g, &dir, VersionKind::Session, None, 60).await.unwrap();
    clock.advance(Duration::from_secs(30));
    clock.advance_wall(Duration::from_secs(900));
    assert_eq!(a.rt().renew_tick(&host).await, RenewTick::Fenced);
    wait_for("serveur d'Alice arrêté", 30, || a.rt().active(&g).is_none()).await;
    // `finish_hosting` retire l'hôte de `active` avant d'appeler `stop` : attendre l'appel lui-même.
    wait_for("stop chez Alice", 30, || a.runner.calls.lock().unwrap().contains(&"stop")).await;
    let calls = a.runner.calls.lock().unwrap().clone();
    assert_eq!(calls, ["start", "save-off", "save-on", "stop"], "save-all flush, puis stop");
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    a.rt().probe_all().await;
    wait_for("fourche visible chez Alice", 30, || a.rt().is_fork(&g)).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Alice héberge ; `joined` : Steve entre puis sort (le serveur compte 0 joueur mais le monde a été joué). Rend le
/// groupe, Bob ayant publié une version plus récente et son bail `Ready` étant prêt à être reçu par Alice.
pub(crate) async fn alice_heberge_et_bob_a_un_bail_plus_fort(joined: bool) -> (Vec<Peer>, GroupId, Lease) {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    assert!(a.node.st.access.serving_group(), "l'accès des membres est ouvert");
    if joined {
        let on_line = a.runner.specs.lock().unwrap()[0].on_line.clone();
        on_line("[12:00:00] [Server thread/INFO]: Steve joined the game");
        on_line("[12:09:00] [Server thread/INFO]: Steve left the game");
        std::fs::write(
            a.runner.specs.lock().unwrap()[0].dir.join("world").join("neuf-minutes.txt"),
            "9 minutes de jeu",
        )
        .unwrap();
    }
    let host = a.rt().active(&g).expect("serveur d'Alice");
    assert_eq!(host.players(), 0);
    // Bob a publié une version plus récente que la base d'Alice : son bail l'emporte au départage.
    let dir = b.dir.path().join("monde-de-bob");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.dat"), "monde de Bob").unwrap();
    let v = b.rt().publish_version(g, &dir, VersionKind::Session, None, 60).await.unwrap();
    wait_for("version de Bob chez Alice", 30, || a.rt().version(&g, &v.id()).is_some()).await;
    let lease = Lease::new(g, b.key(), Some((v.id(), v.header.number))).signed(&*b.node.st.identity);
    (peers, g, lease)
}

/// Un bail concurrent qui l'emporte alors que mon serveur est vide, après une vraie partie : la session est publiée
/// comme branche (`Suspend`), le serveur est arrêté après `save-all flush`, et le partage est fermé (`host_stop_sharing`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bail_concurrent_serveur_vide_publie_et_ferme_le_partage() {
    let (peers, g, lease) = alice_heberge_et_bob_a_un_bail_plus_fort(true).await;
    let (a, b) = (&peers[0], &peers[1]);
    let before = a.rt().heads_of(&g).unwrap().len();
    // Le bail adverse est renouvelé toutes les quelques secondes : plusieurs réceptions, une seule fin de partie.
    for _ in 0..3 {
        a.rt().on_lease(b.key(), lease.clone());
    }
    wait_for("serveur d'Alice arrêté", 30, || a.rt().active(&g).is_none()).await;
    wait_for("partage fermé", 30, || !a.node.st.access.serving_group()).await;
    assert_ne!(a.state_of(&g), HearthStateKind::Hosting);
    assert_eq!(
        a.runner.calls.lock().unwrap().clone(),
        ["start", "save-off", "save-on", "stop"],
        "save-all flush, puis un seul stop"
    );
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    // La session d'Alice est publiée : une branche de plus, visible comme fourche chez Alice et chez Bob.
    a.rt().probe_all().await;
    b.rt().probe_all().await;
    wait_for("session d'Alice publiée (fourche)", 30, || {
        a.rt().is_fork(&g) && a.rt().heads_of(&g).unwrap().len() > before
    })
    .await;
    wait_for("fourche chez Bob", 30, || b.rt().is_fork(&g)).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Personne n'est jamais entré : rien à publier. Le serveur s'arrête quand même et le partage est fermé.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bail_concurrent_serveur_jamais_joue_ne_publie_rien_mais_ferme_le_partage() {
    let (peers, g, lease) = alice_heberge_et_bob_a_un_bail_plus_fort(false).await;
    let (a, b) = (&peers[0], &peers[1]);
    let before = a.rt().heads_of(&g).unwrap().len();
    a.rt().on_lease(b.key(), lease);
    wait_for("serveur d'Alice arrêté", 30, || a.rt().active(&g).is_none()).await;
    wait_for("partage fermé", 30, || !a.node.st.access.serving_group()).await;
    assert_eq!(a.runner.calls.lock().unwrap().clone(), ["start", "stop"], "pas de publication : pas de save-all");
    assert_eq!(a.rt().heads_of(&g).unwrap().len(), before, "aucune version publiée");
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Un joueur est connecté : un bail concurrent ne coupe pas le serveur.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bail_concurrent_serveur_occupe_continue() {
    let (peers, g, lease) = alice_heberge_et_bob_a_un_bail_plus_fort(true).await;
    let (a, b) = (&peers[0], &peers[1]);
    let on_line = a.runner.specs.lock().unwrap()[0].on_line.clone();
    on_line("[12:10:00] [Server thread/INFO]: Steve joined the game");
    assert_eq!(a.rt().active(&g).unwrap().players(), 1);
    a.rt().on_lease(b.key(), lease);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(a.rt().active(&g).is_some(), "le serveur occupé reste");
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    assert!(!a.runner.calls.lock().unwrap().contains(&"stop"));
    assert!(a.node.st.access.serving_group());
    for p in &peers {
        p.stop().await;
    }
}

/// « Redémarrer et installer » avec un serveur de groupe actif (#108) : le serveur est arrêté proprement AVANT
/// l'installation (sous Windows l'installeur ferme le processus) : monde publié, bail relâché, partage
/// fermé. Son partage ne compte pas comme un partage à fermer à la main. Un second appel ne refait rien.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mise_a_jour_arrete_le_serveur_de_groupe_et_publie_le_monde() {
    let (peers, g, _lease) = alice_heberge_et_bob_a_un_bail_plus_fort(true).await;
    let (a, b) = (&peers[0], &peers[1]);
    let before = a.rt().heads_of(&g).unwrap().len();
    assert!(a.node.st.access.serving_group(), "le serveur partage son monde");
    // Tant que le joueur est dans la partie, l'installation est refusée ; le jeu fermé, le serveur reste en arrière-plan.
    assert!(a.node.st.update_blocker().is_some_and(|m| m.contains("partie est en cours")));
    *lock(&a.node.st.game) = None;
    assert_eq!(a.node.st.update_blocker(), None, "un serveur de groupe seul ne bloque pas");
    a.node.st.prepare_update_install().await.unwrap();
    assert!(a.rt().active(&g).is_none(), "serveur arrêté");
    assert!(!a.node.st.access.serving_group(), "partage fermé");
    assert_eq!(a.runner.calls.lock().unwrap().clone(), ["start", "stop"], "un arrêt propre, une seule fois");
    wait_for("bail relâché chez Bob", 20, || b.rt().lease_of_holder(&g, &a.key()).is_none()).await;
    a.rt().probe_all().await;
    assert!(a.rt().heads_of(&g).unwrap().len() > before, "la session est publiée");
    // Idempotent : rien de plus à arrêter.
    a.node.st.prepare_update_install().await.unwrap();
    assert_eq!(a.runner.calls.lock().unwrap().iter().filter(|c| **c == "stop").count(), 1);
    for p in &peers {
        p.stop().await;
    }
}

/// Une partie ou un téléchargement de monde en cours : l'installation est refusée AVANT de toucher au serveur de groupe.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mise_a_jour_refusee_sans_rien_arreter_pendant_une_partie_ou_un_transfert() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let a = &peers[0];
    a.node.st.hearth_play(&id).await.unwrap();
    assert!(a.rt().active(&g).is_some());
    *lock(&a.node.st.game) = Some(a.instance.clone());
    let e = a.node.st.prepare_update_install().await.unwrap_err();
    assert!(e.contains("partie est en cours"), "{e}");
    *lock(&a.node.st.game) = None;
    *lock(&a.node.st.join) = Some(cubelink_app::state::JoinSession { control: Arc::default(), last: Arc::default() });
    let e = a.node.st.prepare_update_install().await.unwrap_err();
    assert!(e.contains("téléchargement de monde"), "{e}");
    assert!(a.rt().active(&g).is_some(), "le serveur n'a pas été arrêté");
    assert!(!a.runner.calls.lock().unwrap().contains(&"stop"));
    *lock(&a.node.st.join) = None;
    a.node.st.prepare_update_install().await.unwrap();
    assert!(a.rt().active(&g).is_none());
    for p in &peers {
        p.stop().await;
    }
}

/// Un partage ouvert à la main (hors serveur de groupe) : l'installation est refusée tant qu'il dure.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mise_a_jour_refusee_pendant_un_partage_manuel() {
    let a = Peer::start("Alice").await;
    assert_eq!(a.node.st.update_blocker(), None);
    a.node.st.host_start_sharing(&a.instance, 0).await.unwrap();
    let e = a.node.st.prepare_update_install().await.unwrap_err();
    assert!(e.contains("partages"), "{e}");
    a.node.st.host_stop_sharing();
    a.node.st.prepare_update_install().await.unwrap();
    a.stop().await;
}
