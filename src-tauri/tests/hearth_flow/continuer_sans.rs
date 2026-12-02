//! « Continuer sans », bannière d'absent et en-tête sans contenu.

use crate::common::wait_for;
use crate::support::*;
use core_lib::types::HearthStateKind;
use cubelink_app::state::lock;
use p2p_lib::hearth::version::VersionKind;

/// Eve publie une version dont personne d'autre n'a le contenu, puis disparaît : « Continuer sans Eve » repart de la
/// dernière version dont le monde est complet (la n° 1), pas de la tête d'Eve. Après le vote, « Jouer » fonctionne.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn continuer_sans_repart_de_la_derniere_version_complete() {
    let (peers, g, id) = group_of(&["Alice", "Bob", "Eve"]).await;
    let (a, b, e) = (&peers[0], &peers[1], &peers[2]);
    // n° 1 d'Alice, complète chez tout le monde.
    let d1 = a.dir.path().join("monde-1");
    small_world(&d1, "monde n° 1");
    let v1 = a.rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("n° 1 complète chez Bob et Eve", 40, || {
        [b, e].iter().all(|p| p.rt().head(&g).is_some_and(|h| h.id() == v1.id() && p.rt().world_complete(&h)))
    })
    .await;
    // n° 2 d'Eve : l'en-tête part chez les autres, mais son contenu n'existe nulle part ailleurs (Eve est ensuite éteinte).
    let v2 = e.rt().record_version(g, VersionKind::Session, Some((v1.id(), 1)), 90, [7; 32], 4096).unwrap();
    wait_for("en-tête n° 2 chez Alice et Bob", 40, || {
        [a, b].iter().all(|p| p.rt().head(&g).is_some_and(|h| h.id() == v2.id()))
    })
    .await;
    e.stop().await;
    for p in [a, b] {
        p.rt().probe_all().await;
        p.rt().test_set_last_seen_days_ago(&g, &e.key(), 8);
    }
    for p in [a, b] {
        assert!(!p.rt().world_complete(&v2), "personne n'a le monde de la n° 2");
        let blocker = p.node.st.hearth.detail(&g).unwrap().blocker.expect("Eve bloque : sa version n'a pas de contenu");
        assert_eq!(blocker.member.public_key, e.node.key());
        assert_eq!(p.rt().complete_head(&g).unwrap().id(), v1.id(), "la tête complète est la n° 1");
    }

    // Bob propose, Alice vote : époque 1, repartie de la n° 1.
    b.node.st.hearth_continue_without(&id, &e.node.key()).await.unwrap();
    wait_for("proposition chez Alice", 20, || !a.node.st.hearth.detail(&g).unwrap().proposals.is_empty()).await;
    let prop = a.node.st.hearth.detail(&g).unwrap().proposals.remove(0);
    assert!(prop.can_vote && prop.kind == "continue_without");
    a.node.st.hearth_vote(&id, &prop.id).await.unwrap();
    wait_for("époque 1 chez Bob", 20, || b.rt().state(&g).is_some_and(|s| s.epoch == 1)).await;
    for p in [a, b] {
        assert_eq!(p.rt().state(&g).unwrap().epoch, 1);
        let head = p.rt().head(&g).unwrap();
        assert_eq!(head.id(), v1.id(), "la nouvelle époque repart de la n° 1, pas de la n° 2 sans contenu");
        assert!(p.rt().world_complete(&head));
        // La base est d'une époque précédente : elle reste annoncée comme version complète (et non « aucune »).
        assert_eq!(p.rt().complete_heads_of(&g), vec![v1.id()], "la base de la nouvelle époque est annoncée");
        assert_eq!(p.rt().complete_head(&g).map(|v| v.id()), Some(v1.id()));
        let d = p.node.st.hearth.detail(&g).unwrap();
        assert!(d.blocker.is_none(), "plus personne ne bloque");
        assert!(
            d.versions.iter().any(|v| v.id == v2.id().to_hex() && v.side_branch),
            "la n° 2 reste restaurable, en branche"
        );
    }

    // « Jouer » fonctionne : Bob héberge à partir du monde de la n° 1.
    b.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(b.state_of(&g), HearthStateKind::Hosting);
    assert!(read_tree(&b.rt().server_dir(&g).join("world"))
        .iter()
        .any(|(n, c)| n == "level.dat" && c == b"monde n\xc2\xb0 1"));
    b.close_game();
    wait_for("serveur de Bob arrêté", 30, || b.state_of(&g) != HearthStateKind::Hosting).await;
    for p in &peers {
        p.stop().await;
    }
}

/// Eve a publié la dernière version et son monde est déjà complet chez Alice : son absence ne bloque rien, pas de
/// bannière « Continuer sans Eve », et la commande est refusée.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pas_de_banniere_quand_le_monde_de_l_absent_est_deja_complet() {
    let (peers, g, id) = group_of(&["Alice", "Eve"]).await;
    let (a, e) = (&peers[0], &peers[1]);
    let d1 = e.dir.path().join("monde-eve");
    small_world(&d1, "monde d'Eve");
    let v1 = e.rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("monde d'Eve complet chez Alice", 40, || {
        a.rt().head(&g).is_some_and(|h| h.id() == v1.id() && a.rt().world_complete(&h))
    })
    .await;
    e.stop().await;
    a.rt().probe_all().await;
    a.rt().test_set_last_seen_days_ago(&g, &e.key(), 8);
    let d = a.node.st.hearth.detail(&g).unwrap();
    assert!(d.blocker.is_none(), "Alice a le monde : Eve ne bloque rien");
    assert_eq!(d.members.iter().find(|m| m.public_key == e.node.key()).unwrap().unseen_days, Some(8));
    let err = a.node.st.hearth_continue_without(&id, &e.node.key()).await.unwrap_err();
    assert!(err.contains("personne ne bloque"), "{err}");
    for p in &peers {
        p.stop().await;
    }
}

/// Alice publie une n° 2 dont personne n'a le contenu (son PC s'éteint avant l'envoi) : l'en-tête arrive chez Bob et Carol.
/// Ils n'annoncent que la n° 1 (la seule complète), Jouer dit « head_unavailable » avec le repli sur la n° 1 au lieu d'échouer
/// sur « aucun membre joignable », et « Jouer depuis la n° 1 » démarre le serveur sur le monde de la n° 1 (fourche à la
/// publication, visible dans la page du serveur).
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn en_tete_sans_contenu_jouer_propose_la_version_precedente() {
    let (peers, g, id) = group_of(&["Alice", "Bob", "Carol"]).await;
    let (a, b, c) = (&peers[0], &peers[1], &peers[2]);
    let d1 = a.dir.path().join("monde-1");
    small_world(&d1, "monde n° 1");
    let v1 = a.rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("n° 1 complète chez Bob et Carol", 40, || {
        [b, c].iter().all(|p| p.rt().head(&g).is_some_and(|h| h.id() == v1.id() && p.rt().world_complete(&h)))
    })
    .await;
    // n° 2 d'Alice : l'en-tête part chez les autres, le contenu n'existe nulle part ailleurs ; Alice s'éteint.
    let v2 = a.rt().record_version(g, VersionKind::Session, Some((v1.id(), 1)), 90, [9; 32], 4096).unwrap();
    wait_for("en-tête n° 2 chez Bob et Carol", 40, || {
        [b, c].iter().all(|p| p.rt().head(&g).is_some_and(|h| h.id() == v2.id()))
    })
    .await;
    a.stop().await;
    for p in [b, c] {
        assert!(!p.rt().world_complete(&v2), "personne n'a le monde de la n° 2");
        assert_eq!(p.rt().complete_heads_of(&g), vec![v1.id()], "seule la n° 1 est annoncée");
    }
    // Chacun voit l'autre à la n° 1, pas à la n° 2 dont il n'a que l'en-tête.
    for (me, other) in [(b, c), (c, b)] {
        me.rt().probe_all().await;
        let d = me.node.st.hearth.detail(&g).unwrap();
        let m = d.members.iter().find(|m| m.public_key == other.node.key()).unwrap();
        assert_eq!(m.version, Some(1), "{} annonce la n° 1 (complète), pas la n° 2", other.name);
        let moi = d.members.iter().find(|m| m.is_me).unwrap();
        assert_eq!((moi.version, moi.sync.as_str()), (Some(1), "behind"), "mon monde le plus avancé est la n° 1");
    }

    // Jouer : erreur typée avec le repli, jamais « aucun membre joignable ».
    b.node.st.hearth_eula_accept();
    let refus = b.node.st.hearth_play(&id).await.unwrap_err();
    assert_eq!(refus, "head_unavailable|2|1|Alice", "{refus}");
    assert_ne!(b.state_of(&g), HearthStateKind::Hosting);
    assert!(b.runner.calls.lock().unwrap().is_empty(), "aucun serveur démarré, aucun bail annoncé pour rien");

    // Jouer depuis la n° 1 : Bob héberge le monde de la n° 1.
    b.node.st.hearth_play_from_previous(&id).await.unwrap();
    assert_eq!(b.state_of(&g), HearthStateKind::Hosting);
    assert!(read_tree(&b.rt().server_dir(&g).join("world"))
        .iter()
        .any(|(n, c)| n == "level.dat" && c == b"monde n\xc2\xb0 1"));
    let lease = lock(&b.rt().active(&g).expect("serveur de Bob").lease).clone();
    assert_eq!(lease.base_version, Some(v1.id()), "le bail part de la n° 1");

    // Fin de partie : la session de Bob est une nouvelle version fille de la n° 1, face à la n° 2 d'Alice : fourche visible.
    b.close_game();
    wait_for("serveur de Bob arrêté", 30, || b.state_of(&g) != HearthStateKind::Hosting).await;
    // Même course : la reprise de Bob est publiée un peu après la sortie de l'état « Hosting ».
    wait_for("fourche chez Bob : la n° 2 d'Alice et sa reprise", 30, || b.rt().is_fork(&g)).await;
    let d = b.node.st.hearth.detail(&g).unwrap();
    assert_eq!(d.fork.len(), 2, "la page du serveur propose de choisir entre les deux branches");
    for p in &peers {
        p.stop().await;
    }
}
