//! Hébergement : confirmation explicite, chat vocal, point de reprise interrompu.

use crate::common::{befriend, wait_for};
use crate::support::*;
use core_lib::types::HearthStateKind;
use cubelink_app::hearth::EULA_REQUIRED;
use p2p_lib::hearth::model::GroupId;
use p2p_lib::hearth::version::VersionKind;

/// Personne d'autre en ligne (#93) : le clic sur Jouer ne démarre rien et demande une confirmation explicite
/// (`confirm_host|alone|…`) ; après `hearth_confirm_host`, le serveur démarre une seule fois, sans seconde demande ni relance
/// automatique, et la confirmation est consommée.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn heberger_seul_demande_une_confirmation_explicite() {
    let (a, b) = (Peer::start("Alice").await, Peer::start("Bob").await);
    befriend(&a.node, &b.node).await;
    wait_for("ami chez Bob", 20, || b.node.st.friends.is_friend(&a.node.key()).unwrap()).await;
    let card = a.node.st.hearth_create("Duo", &a.instance, None, vec![b.node.key()]).await.unwrap();
    let g = GroupId::from_hex(&card.id).unwrap();
    a.node.st.hearth_eula_accept();
    b.stop().await;
    assert_eq!(a.state_of(&g), HearthStateKind::Blocked);

    // Premier clic : la question, rien d'annoncé ni de démarré. Un second clic ne vaut pas confirmation.
    for _ in 0..2 {
        let e = a.node.st.hearth_play(&card.id).await.unwrap_err();
        assert_eq!(e, "confirm_host|alone|Bob", "{e}");
        assert!(a.launcher.launched.lock().unwrap().is_empty(), "rien ne démarre sans confirmation");
        assert!(a.runner.calls.lock().unwrap().is_empty(), "aucun serveur démarré");
        assert!(a.rt().active(&g).is_none());
        assert!(!a.rt().confirmation_pending(&g), "poser la question ne confirme rien");
        assert_eq!(a.state_of(&g), HearthStateKind::Blocked);
    }

    // Confirmé : un seul démarrage, la confirmation est consommée.
    a.node.st.hearth_confirm_host(&card.id).unwrap();
    assert!(a.rt().confirmation_pending(&g));
    a.node.st.hearth_play(&card.id).await.unwrap();
    assert!(!a.launcher.launched.lock().unwrap().is_empty(), "le serveur et le jeu ont démarré");
    let starts = a.runner.calls.lock().unwrap().iter().filter(|c| **c == "start").count();
    assert_eq!(starts, 1, "un seul démarrage, pas de relance automatique");
    assert!(!a.rt().confirmation_pending(&g), "la confirmation est consommée");
    a.stop().await;
}

/// L'EULA manquant n'efface pas la confirmation (l'écran relance juste après « J'accepte »), un échec ou une autre décision
/// l'efface : une confirmation périmée ne sert jamais à un clic ultérieur.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn la_confirmation_survit_a_l_eula_et_ne_survit_pas_a_un_echec() {
    let (a, b) = (Peer::start("Alice").await, Peer::start("Bob").await);
    befriend(&a.node, &b.node).await;
    wait_for("ami chez Bob", 20, || b.node.st.friends.is_friend(&a.node.key()).unwrap()).await;
    let card = a.node.st.hearth_create("Duo", &a.instance, None, vec![b.node.key()]).await.unwrap();
    let g = GroupId::from_hex(&card.id).unwrap();
    b.stop().await;

    a.node.st.hearth_confirm_host(&card.id).unwrap();
    assert_eq!(a.node.st.hearth_play(&card.id).await.unwrap_err(), EULA_REQUIRED);
    assert!(a.rt().confirmation_pending(&g), "l'EULA ne perd pas la confirmation");
    a.node.st.hearth_eula_accept();
    a.node.st.hearth_play(&card.id).await.unwrap();
    assert_eq!(a.runner.calls.lock().unwrap().iter().filter(|c| **c == "start").count(), 1);
    assert!(!a.rt().confirmation_pending(&g));

    // Un échec autre que l'EULA, ou une fin réussie (Join, Sync…), efface la confirmation ; seul l'EULA la garde.
    for (r, kept) in [(Err("boum".to_string()), false), (Ok(()), false), (Err(EULA_REQUIRED.to_string()), true)] {
        a.node.st.hearth_confirm_host(&card.id).unwrap();
        a.rt().settle_confirmation(&g, &r);
        assert_eq!(a.rt().confirmation_pending(&g), kept, "{r:?}");
        a.rt().settle_confirmation(&g, &Err("fin".into()));
    }
    a.stop().await;
}

/// Bail « au mieux » avec des membres joignables mais sans majorité (§ 3.4) : le même contrat, `confirm_host|best_effort|…`,
/// sans rien annoncer ; confirmé, un seul démarrage.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn bail_au_mieux_demande_la_meme_confirmation() {
    let (peers, g, id) = group_of(&["Alice", "Bob", "Chloe", "Dan"]).await;
    let a = &peers[0];
    peers[2].stop().await;
    peers[3].stop().await;
    let e = a.node.st.hearth_play(&id).await.unwrap_err();
    assert_eq!(e, "confirm_host|best_effort|2|4|3", "{e}");
    assert!(a.runner.calls.lock().unwrap().is_empty(), "aucun serveur démarré");
    assert!(a.rt().active(&g).is_none());
    assert!(!a.rt().confirmation_pending(&g));
    // Un second clic ne vaut pas confirmation.
    assert!(a.node.st.hearth_play(&id).await.unwrap_err().starts_with("confirm_host|best_effort|"));
    assert!(a.launcher.launched.lock().unwrap().is_empty());

    a.node.st.hearth_confirm_host(&id).unwrap();
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.runner.calls.lock().unwrap().iter().filter(|c| **c == "start").count(), 1, "un seul démarrage");
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    assert!(!a.rt().confirmation_pending(&g));
    for p in &peers[..2] {
        p.stop().await;
    }
}

/// Simple Voice Chat dans les mods de l'instance (§ 6.7) : la carte porte `voice_unsupported`, qui suit l'ajout et le
/// retrait du jar (le serveur du groupe ne charge pas le chat vocal).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn carte_signale_le_chat_vocal_non_pris_en_charge() {
    let a = Peer::start("Alice").await;
    let b = Peer::start("Bob").await;
    befriend(&a.node, &b.node).await;
    wait_for("ami chez Bob", 20, || b.node.st.friends.is_friend(&a.node.key()).unwrap()).await;
    let card = a.node.st.hearth_create("Duo", &a.instance, None, vec![b.node.key()]).await.unwrap();
    b.stop().await;
    let g = GroupId::from_hex(&card.id).unwrap();
    assert!(!a.rt().card(&g).unwrap().voice_unsupported);
    let mods = a.node.st.instances.game_dir(&a.instance).unwrap().join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("lithium-fabric-0.13.jar"), b"x").unwrap();
    assert!(!a.rt().card(&g).unwrap().voice_unsupported, "un autre mod ne déclenche rien");
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    std::fs::write(mods.join("voicechat-fabric-1.21.1-2.5.26.jar"), b"x").unwrap();
    // La date du dossier change à chaque ajout : le cache ne masque pas le nouveau jar.
    assert!(a.rt().card(&g).unwrap().voice_unsupported);
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    std::fs::remove_file(mods.join("voicechat-fabric-1.21.1-2.5.26.jar")).unwrap();
    assert!(!a.rt().card(&g).unwrap().voice_unsupported);
    a.stop().await;
}

/// Point de reprise interrompu pendant l'attente de `save-on` (arrêt du serveur au même moment) : la version de reprise
/// est déjà enregistrée, la `Session` finale doit en être l'enfant. Sinon V et S seraient deux enfants du même parent :
/// deux têtes, donc une fausse fourche « Deux versions » après une partie normale.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn point_de_reprise_interrompu_pendant_save_on_ne_fourche_pas() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let a = &peers[0];
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    let host = a.rt().active(&g).expect("serveur d'Alice");
    a.runner.hang_end.store(true, std::sync::atomic::Ordering::SeqCst);
    let before = a.runner.calls.lock().unwrap().iter().filter(|c| **c == "save-on").count();
    let rt = a.rt().clone();
    let h = host.clone();
    let task = tokio::spawn(async move {
        rt.checkpoint(&h).await.map(|v| v.expect("le monde a changé : une version est publiée"))
    });
    // `save-on` est demandé : la version de reprise est déjà publiée, et la tâche attend la confirmation.
    wait_for("point de reprise en attente de save-on", 30, || {
        a.runner.calls.lock().unwrap().iter().filter(|c| **c == "save-on").count() > before
    })
    .await;
    let v = a.rt().head(&g).expect("la version de reprise est la tête");
    assert_eq!(v.header.kind, VersionKind::Checkpoint);
    // L'arrêt annule la tâche comme le fait `finish_hosting` (`t.abort()`), puis publie la Session.
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    a.runner.hang_end.store(false, std::sync::atomic::Ordering::SeqCst);
    let s = a.rt().finish_hosting(g).await.unwrap().expect("la session est publiée");
    assert_eq!(s.header.kind, VersionKind::Session);
    assert_eq!(s.header.parent, Some(v.id()), "la session prolonge le point de reprise");
    assert_eq!(s.header.number, v.header.number + 1);
    assert_eq!(a.rt().head(&g).expect("une seule tête").id(), s.id());
    assert!(!a.rt().is_fork(&g), "aucune fourche");
    for p in &peers {
        p.stop().await;
    }
}
