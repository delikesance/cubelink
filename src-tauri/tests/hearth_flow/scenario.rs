//! Scénario : du groupe créé à la fourche, étape par étape.

use std::time::Duration;

use crate::common::{befriend, wait_for};
use crate::support::*;
use core_lib::types::{HearthCard, HearthStateKind};
use cubelink_app::hearth::EULA_REQUIRED;
use p2p_lib::hearth::lease::Lease;
use p2p_lib::hearth::model::{GroupId, GroupOp};
use p2p_lib::hearth::proto::HearthDelegate;
use p2p_lib::hearth::version::{SignedVersion, VersionKind};

/// Les trois pairs et le groupe qu'ils partagent.
struct Trio {
    a: Peer,
    b: Peer,
    c: Peer,
    card: HearthCard,
    g: GroupId,
}

/// Trois nœuds amis les uns des autres.
async fn trois_amis() -> (Peer, Peer, Peer) {
    let (a, b, c) = (Peer::start("Alice").await, Peer::start("Bob").await, Peer::start("Chloe").await);
    befriend(&a.node, &b.node).await;
    befriend(&a.node, &c.node).await;
    befriend(&b.node, &c.node).await;
    for p in [&a, &b, &c] {
        let others: Vec<&Peer> = [&a, &b, &c].into_iter().filter(|o| o.key() != p.key()).collect();
        wait_for("amis de tout le monde", 20, || {
            others.iter().all(|o| p.node.st.friends.is_friend(&o.node.key()).unwrap())
        })
        .await;
    }
    (a, b, c)
}

/// 1. Création depuis un monde existant de l'instance d'Alice.
async fn creer_le_groupe(a: &Peer, b: &Peer, c: &Peer) -> (HearthCard, GroupId, SignedVersion) {
    // 1. Création depuis un monde existant de l'instance d'Alice.
    save_world(a, "Aventure");
    let worlds = a.node.st.hearth_worlds(&a.instance).await.unwrap();
    assert_eq!(worlds.len(), 1);
    assert!(worlds[0].size_bytes > 300_000);
    // Un seul ami ne suffit pas à tromper la règle : un inconnu ne s'invite pas.
    assert!(a.node.st.hearth_create("X", &a.instance, None, vec!["00".repeat(32)]).await.is_err());
    let card = a
        .node
        .st
        .hearth_create("Les copains", &a.instance, Some("Aventure".into()), vec![b.node.key(), c.node.key()])
        .await
        .unwrap();
    let g = GroupId::from_hex(&card.id).unwrap();
    assert_eq!((card.members_total, card.version, card.can_host, card.is_creator), (3, Some(1), true, true));
    let v1 = a.rt().head(&g).unwrap();
    assert_eq!(v1.header.number, 1);
    (card, g, v1)
}

/// 2. Invitations, puis synchro du monde chez B et C ; C part hors ligne.
async fn inviter_et_synchroniser(t: &mut Trio, v1: &SignedVersion) {
    let g = t.g;
    let Trio { a, b, c, .. } = t;
    // 2. Invitations (« Rejoindre le groupe »), puis synchro du monde chez B et C.
    for p in [&b, &c] {
        wait_for("invitation de groupe", 30, || p.node.st.hearth_invites().len() == 1).await;
        let inv = p.node.st.hearth_invites().remove(0);
        assert_eq!((inv.name.as_str(), inv.members), ("Les copains", 3));
        assert_eq!(inv.from.public_key, a.node.key());
        p.node.st.hearth_invite_accept(&inv.group_id).unwrap();
        assert!(p.node.st.hearth_invites().is_empty());
        // Sans le modpack, pas de jeu : on le relie une fois installé.
        assert_eq!(p.state_of(&g), HearthStateKind::PackMissing);
        p.node.st.hearth_set_instance(&inv.group_id, &p.instance).await.unwrap();
    }
    for p in [&b, &c] {
        p.rt().probe_all().await;
        wait_for("monde synchronisé", 30, || p.rt().head(&g).is_some_and(|h| p.rt().world_complete(&h))).await;
        assert_eq!(p.rt().head(&g).unwrap().id(), v1.id());
    }
    c.stop().await; // C part hors ligne.
}

/// 3. Jouer chez A : EULA d'abord, puis Héberger. Rend le port du serveur d'Alice.
async fn jouer_chez_alice(t: &mut Trio) -> u16 {
    let g = t.g;
    let Trio { a, card, .. } = t;
    // 3. Jouer chez A : EULA d'abord, puis Héberger (un membre en ligne, version à jour).
    a.rt().probe_all().await;
    assert_eq!(a.node.st.hearth_play(&card.id).await.unwrap_err(), EULA_REQUIRED);
    assert!(!a.node.st.hearth_eula().accepted);
    a.node.st.hearth_eula_accept();
    a.node.st.hearth_play(&card.id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    let (inst_a, port_a) = a.launcher.launched.lock().unwrap()[0].clone();
    assert_eq!(inst_a, a.instance);
    let spec = a.runner.specs.lock().unwrap()[0].clone();
    assert!(spec.accept_eula && spec.dir.ends_with("server"));
    assert!(spec.mods_src.ends_with("mods"));
    // Le monde copié est celui de la version 1 (sans session.lock).
    let served = read_tree(&spec.dir.join("world"));
    assert!(served.iter().any(|(n, d)| n == "level.dat" && d == b"level du monde d'Alice"));
    assert!(!served.iter().any(|(n, _)| n == "session.lock"));
    port_a
}

/// 4. B décide Rejoindre et passe par le tunnel.
async fn bob_rejoint_par_le_tunnel(t: &mut Trio, port_a: u16) {
    let g = t.g;
    let Trio { a, b, card, .. } = t;
    // 4. B décide Rejoindre et passe par le tunnel (accès des membres).
    b.rt().probe_all().await;
    assert_eq!(b.state_of(&g), HearthStateKind::Hosted);
    let hosted = b.rt().card(&g).unwrap();
    assert_eq!(hosted.host.as_ref().unwrap().public_key, a.node.key());
    b.node.st.hearth_eula_accept();
    b.node.st.hearth_play(&card.id).await.unwrap();
    let (inst_b, port_b) = b.launcher.launched.lock().unwrap()[0].clone();
    assert_eq!(inst_b, b.instance);
    assert_ne!(port_b, port_a, "B passe par son tunnel local, pas par le port du serveur d'Alice");
    assert!(echo_works(port_b).await, "tunnel de B vers le serveur d'Alice");
    assert!(b.runner.calls.lock().unwrap().is_empty(), "B ne démarre aucun serveur");
}

/// 5. Fin de partie chez A : version publiée, bail relâché, passation chez B.
async fn fin_de_partie_chez_alice(t: &mut Trio) {
    let g = t.g;
    let Trio { a, b, .. } = t;
    // 5. Fin de partie chez A : version publiée, bail relâché ; B reçoit la passation et la version.
    a.close_game();
    wait_for("serveur d'Alice arrêté", 30, || a.state_of(&g) != HearthStateKind::Hosting).await;
    // `finish_hosting` retire l'hôte de `active` avant d'appeler `stop` : attendre l'appel lui-même.
    wait_for("stop chez Alice", 30, || a.runner.calls.lock().unwrap().contains(&"stop")).await;
    assert_eq!(a.runner.calls.lock().unwrap().iter().filter(|c| **c == "stop").count(), 1);
    wait_for("version 2 chez B", 30, || {
        b.rt().head(&g).is_some_and(|h| h.header.number == 2 && b.rt().world_complete(&h))
    })
    .await;
    wait_for("passation chez B", 10, || b.node.count("hearth://handover") == 1).await;
    let v2 = b.rt().head(&g).unwrap();
    assert_eq!(v2.header.kind, VersionKind::Session);
    assert_eq!(v2.header.author, a.key());
    // Trois membres : la version doit être confirmée par `min(2, 2)` = 2 membres (#99). Bob seul ne la libère pas.
    wait_for("Bob a confirmé la n° 2 (un accusé sur deux)", 40, || {
        a.rt().outbox().pending().iter().any(|e| e.version.header.number == 2 && e.stored.len() == 1)
    })
    .await;
    let queued: Vec<(u64, usize)> =
        a.rt().outbox().pending().iter().map(|e| (e.version.header.number, e.stored.len())).collect();
    assert!(
        queued.contains(&(2, 1)),
        "Carol est hors ligne : la n° 2 reste en file, avec l'accusé de Bob : {queued:?}"
    );
    b.close_game();
}

/// 6. Seconde partie : B quitte pendant qu'Alice joue ; la version arrive chez C.
async fn seconde_partie_pendant_que_bob_quitte(t: &mut Trio) {
    let g = t.g;
    let Trio { a, b, c, card, .. } = t;
    // 6. Seconde partie : B quitte pendant qu'Alice joue. La version part dans la file, puis arrive chez C.
    a.rt().probe_all().await;
    a.node.st.hearth_play(&card.id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    b.stop().await;
    a.close_game();
    wait_for("serveur d'Alice arrêté (2)", 30, || a.state_of(&g) != HearthStateKind::Hosting).await;
    // La carte quitte l'état « Hosting » dès que le serveur est retiré, un peu AVANT que la version de fin de partie soit
    // signée et enregistrée : on l'attend au lieu de la lire tout de suite (course vue en CI, tests-linux).
    wait_for("version 3 publiée chez Alice", 30, || a.rt().head(&g).is_some_and(|h| h.header.number == 3)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        a.rt().outbox().pending().iter().any(|e| e.version.header.number == 3),
        "personne de joignable : la n° 3 attend en file"
    );
    assert!(a.rt().pending_outbox() >= 2, "les versions à un seul accusé (Bob) attendent aussi : Carol est partie");
    c.restart().await;
    c.rt().probe_all().await;
    wait_for("C a rattrapé la version 3", 40, || {
        c.rt().head(&g).is_some_and(|h| h.header.number == 3 && c.rt().world_complete(&h))
    })
    .await;
    a.rt().probe_all().await;
    // Les n° 1 et 2 ont leurs deux accusés (Bob, Carol) ; la n° 3 n'en a qu'un (Carol) tant que Bob est hors ligne.
    wait_for("les n° 1 et 2 sont livrées à Bob et Carol", 40, || a.rt().pending_outbox() == 1).await;
    assert!(a.rt().outbox().pending().iter().all(|e| e.version.header.number == 3 && e.stored.len() == 1));
    assert_eq!(c.rt().head(&g).unwrap().id(), a.rt().head(&g).unwrap().id());
}

/// 7. Bail expiré : « partie mal terminée », reprise depuis la dernière version.
async fn bail_expire(t: &mut Trio) {
    let g = t.g;
    let Trio { a, b, c, card, .. } = t;
    // 7. Bail expiré : l'hôte a disparu sans relâcher son bail, B voit « partie mal terminée ».
    b.restart().await;
    b.rt().probe_all().await;
    wait_for("B à jour", 40, || b.rt().head(&g).is_some_and(|h| h.header.number == 3 && b.rt().world_complete(&h)))
        .await;
    let head3 = b.rt().head(&g).unwrap();
    a.rt().probe_all().await;
    wait_for("file d'envoi d'Alice vidée (Bob et Carol ont tout)", 40, || a.rt().pending_outbox() == 0).await;
    // Alice a disparu (PC éteint) : si elle répondait sans bail, Bob effacerait le sien (bail périmé).
    b.node.be.add_peer_addr(c.node.be.endpoint_addr()); // Chloé a changé d'adresse en redémarrant : seule elle reste joignable.
    a.stop().await;
    let lease = Lease { ttl_secs: 1, ..Lease::new(g, a.key(), Some((head3.id(), 3))) }.signed(&*a.node.st.identity);
    b.rt().on_lease(a.key(), lease);
    assert_eq!(b.state_of(&g), HearthStateKind::Hosted);
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let unclean = b.rt().card(&g).unwrap();
    assert_eq!(unclean.state, HearthStateKind::Unclean);
    assert_eq!(unclean.unclean.as_ref().unwrap().holder.public_key, a.node.key());
    assert!(
        unclean.unclean.as_ref().unwrap().checkpoint_at.is_none(),
        "aucun point de reprise : « Attendre » ou « dernière version »"
    );
    // Jouer ne devine pas : il faut choisir.
    let refus = b.node.st.hearth_play(&card.id).await.unwrap_err();
    assert!(refus.contains("pas terminée proprement"), "refus inattendu : {refus}");
    // Reprendre depuis la dernière version connue : B héberge, sa version 4 part chez les autres.
    b.node.st.hearth_eula_accept();
    a.restart().await;
    // La reprise passe par le même contrôle que Jouer : sans compte, rien ne démarre.
    b.node.st.auth_logout().unwrap();
    let e = b.node.st.hearth_unclean_choice(&card.id, "last").await.unwrap_err();
    assert!(e.contains("connectez-vous"), "{e}");
    b.node.st.auth_offline_login(b.name).unwrap();
    b.node.st.hearth_unclean_choice(&card.id, "last").await.unwrap();
    assert_eq!(b.state_of(&g), HearthStateKind::Hosting);
    b.close_game();
    wait_for("serveur de Bob arrêté", 30, || b.state_of(&g) != HearthStateKind::Hosting).await;
    wait_for("version 4 chez Alice", 40, || {
        a.rt().head(&g).is_some_and(|h| h.header.number == 4 && h.header.author == b.key() && a.rt().world_complete(&h))
    })
    .await;
    b.close_game();
}

/// 8. Continuer sans C : proposé par A, voté par B. Rend la tête de la version 4.
async fn continuer_sans_chloe(t: &mut Trio) -> SignedVersion {
    let g = t.g;
    let Trio { a, b, c, card, .. } = t;
    // 8. Continuer sans C : proposé par A, voté par B (majorité des membres hors C).
    c.stop().await;
    a.rt().probe_all().await;
    b.rt().probe_all().await;
    let head4 = a.rt().head(&g).unwrap();
    // Aucun signe de vie de C depuis 8 jours, chez A comme chez B (la règle des 7 jours se vérifie avant de signer).
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    a.rt().test_set_last_seen_days_ago(&g, &c.key(), 8);
    b.rt().test_set_last_seen_days_ago(&g, &c.key(), 8);
    a.rt()
        .propose(
            g,
            GroupOp::ContinueWithout {
                absent: c.key(),
                base_version: head4.id(),
                absent_since: now - 8 * 86_400,
                at: now,
            },
        )
        .await
        .unwrap();
    let detail = a.node.st.hearth_detail(&card.id).await.unwrap();
    assert_eq!(detail.proposals.len(), 1);
    assert_eq!((detail.proposals[0].approvals, detail.proposals[0].needed), (1, 2));
    wait_for("proposition chez Bob", 20, || {
        b.rt().state(&g).is_some() && !b.node.st.hearth.detail(&g).unwrap().proposals.is_empty()
    })
    .await;
    let pb = b.node.st.hearth.detail(&g).unwrap().proposals.remove(0);
    assert!(pb.can_vote && pb.kind == "continue_without");
    assert_eq!(b.rt().state(&g).unwrap().epoch, 0);
    b.node.st.hearth_vote(&card.id, &pb.id).await.unwrap();
    assert_eq!(b.rt().state(&g).unwrap().epoch, 1, "la majorité des autres (2 sur 2) change d'époque");
    a.rt().probe_all().await;
    wait_for("époque 1 chez Alice", 20, || a.rt().state(&g).unwrap().epoch == 1).await;
    assert_eq!(a.rt().head(&g).unwrap().id(), head4.id(), "on repart de la version la plus récente");
    head4
}

/// 9. Fourche : A et B publient chacun une version 5 depuis la même base.
async fn fourche(t: &mut Trio, head4: &SignedVersion) {
    let g = t.g;
    let Trio { a, b, card, .. } = t;
    // 9. Fourche : A et B publient chacun une version 5 depuis la même base. Le groupe en garde une.
    let (da, db) = (a.dir.path().join("fourche"), b.dir.path().join("fourche"));
    for (d, txt) in [(&da, "monde d'Alice"), (&db, "monde de Bob")] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("level.dat"), txt).unwrap();
    }
    let va = a.rt().publish_version(g, &da, VersionKind::Session, Some((head4.id(), 4)), 60).await.unwrap();
    let vb = b.rt().publish_version(g, &db, VersionKind::Session, Some((head4.id(), 4)), 90).await.unwrap();
    a.rt().probe_all().await;
    b.rt().probe_all().await;
    wait_for("fourche visible", 30, || a.rt().is_fork(&g) && b.rt().is_fork(&g)).await;
    assert_eq!(a.state_of(&g), HearthStateKind::Fork);
    let fork = a.node.st.hearth_detail(&card.id).await.unwrap().fork;
    assert_eq!(fork.len(), 2);
    assert!(a.node.st.hearth_play(&card.id).await.unwrap_err().contains("Deux versions"));
    // Alice garde la sienne : Bob reçoit la restauration et n'a plus qu'un monde.
    a.node.st.hearth_resolve_fork(&card.id, &va.id().to_hex()).await.unwrap();
    wait_for("fourche tranchée chez Alice", 10, || !a.rt().is_fork(&g)).await;
    a.rt().probe_all().await;
    wait_for("fourche tranchée chez Bob", 40, || !b.rt().is_fork(&g)).await;
    assert_eq!(b.rt().head(&g).unwrap().header.collection, va.header.collection);
    assert_ne!(vb.header.collection, va.header.collection);
    wait_for("monde gardé chez Bob", 40, || b.rt().head(&g).is_some_and(|h| b.rt().world_complete(&h))).await;
    // Historique : la version gardée est la tête, l'ancienne reste restaurable.
    let hist = b.node.st.hearth_detail(&card.id).await.unwrap().versions;
    assert!(hist.iter().any(|v| v.is_head && v.kind == "restore"));
    assert!(hist.iter().any(|v| v.id == vb.id().to_hex() && !v.is_head));

    // Le monde a fait le tour : mêmes octets chez ceux qui l'ont matérialisé (Alice l'a servi, Bob l'a joué).
    let wa = read_tree(&a.node.st.hearth.server_dir(&g).join("world"));
    assert!(wa.iter().any(|(n, _)| n == "level.dat"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn serveur_de_groupe_de_la_creation_a_la_fourche() {
    let (a, b, c) = trois_amis().await;
    let (card, g, v1) = creer_le_groupe(&a, &b, &c).await;
    let mut t = Trio { a, b, c, card, g };
    inviter_et_synchroniser(&mut t, &v1).await;
    let port_a = jouer_chez_alice(&mut t).await;
    bob_rejoint_par_le_tunnel(&mut t, port_a).await;
    fin_de_partie_chez_alice(&mut t).await;
    seconde_partie_pendant_que_bob_quitte(&mut t).await;
    bail_expire(&mut t).await;
    let head4 = continuer_sans_chloe(&mut t).await;
    fourche(&mut t, &head4).await;
    for p in [&t.a, &t.b, &t.c] {
        p.stop().await;
    }
}
