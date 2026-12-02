//! Vie du groupe : interrupteur, oubli, départs, invitations.

use crate::common::wait_for;
use crate::support::*;
use core_lib::types::HearthStateKind;
use cubelink_app::hearth::LeaveError;
use p2p_lib::hearth::model::GroupId;
use p2p_lib::hearth::proto::HearthDelegate;
use p2p_lib::hearth::version::VersionKind;
use std::collections::BTreeSet;

/// Interrupteur de sécurité : coupé, les commandes refusent avec un message clair, la lecture d'état reste possible, et le
/// protocole `cubelink/hearth/1` ne reconnaît plus ni amis ni membres.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupteur_coupe_refuse_les_commandes_et_les_pairs() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    assert!(a.rt().is_friend(&b.key()));
    assert!(a.rt().group_state(&g).is_some());
    a.rt().set_enabled(false);
    assert!(!a.node.st.hearth_enabled());
    let e = a.node.st.hearth_play(&id).await.unwrap_err();
    assert!(e.contains("désactivés"), "{e}");
    assert!(a.node.st.hearth_create("X", &a.instance, None, vec![]).await.unwrap_err().contains("désactivés"));
    assert!(a.node.st.hearth_leave(&id, false).await.unwrap_err().to_string().contains("désactivés"));
    assert_eq!(a.node.st.hearth_list().len(), 1, "la lecture d'état reste possible");
    assert!(!a.rt().is_friend(&b.key()), "le protocole refuse les pairs");
    assert!(a.rt().group_state(&g).is_none());
    a.rt().set_enabled(true);
    assert!(a.rt().group_state(&g).is_some());
    for p in &peers {
        p.stop().await;
    }
}

/// Oublier un groupe pendant qu'on l'héberge : le serveur est arrêté, l'accès fermé, les données supprimées.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oublier_un_groupe_arrete_l_hote_et_supprime_les_donnees() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let a = &peers[0];
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    let dir = a.rt().server_dir(&g);
    assert!(dir.is_dir());
    a.rt().forget_group_wait(&g).await.unwrap();
    assert!(a.runner.calls.lock().unwrap().contains(&"stop"), "le serveur actif est arrêté");
    assert!(a.rt().active(&g).is_none());
    assert!(a.rt().state(&g).is_none());
    assert!(!dir.exists(), "les données du groupe sont supprimées");
    assert!(!a.node.st.access.serving_group(), "l'accès du groupe est fermé");
    for p in &peers {
        p.stop().await;
    }
}

/// Dernier membre : « Quitter » est refusé avec le code `LastMember`, AVANT d'arrêter mon serveur, et le monde reste sur le
/// disque (#57 : l'écran ne doit plus pouvoir effacer la seule copie sur une erreur).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quitter_en_dernier_membre_refuse_et_garde_le_monde() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    // Bob part : Alice devient la seule membre.
    b.node.st.hearth_leave(&id, false).await.unwrap();
    wait_for("Alice est seule", 30, || a.rt().state(&g).is_some_and(|s| s.members.len() == 1)).await;
    a.node.st.hearth_play(&id).await.unwrap();
    assert_eq!(a.state_of(&g), HearthStateKind::Hosting);
    let dir = a.rt().server_dir(&g);
    assert!(dir.is_dir());
    assert_eq!(a.node.st.hearth_leave(&id, false).await.unwrap_err(), LeaveError::LastMember);
    assert!(a.rt().state(&g).is_some(), "le groupe existe toujours");
    assert!(dir.is_dir(), "le dossier du monde existe toujours");
    assert!(a.rt().active(&g).is_some(), "mon serveur n'a pas été arrêté");
    assert!(!a.runner.calls.lock().unwrap().contains(&"stop"));
    a.stop().await;
}

/// Personne n'est joignable et rien n'attend dans la file : « Quitter » rejette `Unreachable` (et non un message libre),
/// sans rien supprimer, et reste rejouable ; seul `hearth_forget` (choix explicite de l'utilisateur) efface ensuite le
/// monde de ce PC.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quitter_sans_personne_de_joignable_ne_supprime_rien() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    let dir = a.rt().server_dir(&g);
    std::fs::create_dir_all(&dir).unwrap();
    b.stop().await;
    assert_eq!(a.node.st.hearth_leave(&id, false).await.unwrap_err(), LeaveError::Unreachable);
    assert!(a.rt().state(&g).is_some() && dir.is_dir(), "rien n'est supprimé");
    assert_eq!(a.node.st.hearth_leave(&id, false).await.unwrap_err(), LeaveError::Unreachable, "rejouable");
    assert!(a.rt().state(&g).is_some() && dir.is_dir());
    a.node.st.hearth_forget(&id).await.unwrap();
    assert!(a.rt().state(&g).is_none());
    assert!(!dir.exists(), "forget supprime le monde local");
    a.stop().await;
}

/// #56 : Alice joue puis quitte tout de suite. Sa `Session` est en file au moment de signer `Leave` : elle doit être remise à
/// Bob AVANT que le groupe soit oublié (avant le correctif, `forget_now` la jetait de la file). En loopback la remise est vite faite : ce scénario garde le chemin
/// nominal ; le refus quand la remise est impossible est couvert par le test suivant, qui échouait avant le correctif.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quitter_juste_apres_une_partie_la_session_arrive_chez_bob() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.node.st.hearth_play(&id).await.unwrap();
    let dir = a.rt().server_dir(&g);
    a.close_game();
    a.node.st.hearth_leave(&id, false).await.unwrap();
    assert!(a.rt().state(&g).is_none(), "Alice a quitté");
    wait_for("son monde local est supprimé", 30, || !dir.exists()).await;
    wait_for("la Session d'Alice est chez Bob", 30, || {
        b.rt().head(&g).is_some_and(|h| {
            h.header.author == a.key() && h.header.kind == VersionKind::Session && b.rt().world_complete(&h)
        })
    })
    .await;
    for p in &peers {
        p.stop().await;
    }
}

/// #56 : la dernière partie n'a pu être remise à personne (Bob est hors ligne) : « Quitter » rejette `OutboxPending` sans rien
/// supprimer (la version reste en file, le serveur est arrêté), vite et en restant rejouable. `force` saute l'attente et
/// retombe sur `Unreachable` (#57), puis seul `hearth_forget` efface le monde.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quitter_avec_une_partie_non_envoyee_refuse_puis_force() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    a.node.st.hearth_play(&id).await.unwrap();
    let dir = a.rt().server_dir(&g);
    a.close_game();
    b.stop().await;
    let t = std::time::Instant::now();
    assert_eq!(a.node.st.hearth_leave(&id, false).await.unwrap_err(), LeaveError::OutboxPending);
    assert!(
        t.elapsed() < std::time::Duration::from_secs(30),
        "personne de joignable : pas d'attente de 5 minutes ({:?})",
        t.elapsed()
    );
    assert!(a.rt().state(&g).is_some() && dir.is_dir(), "rien n'est supprimé");
    assert!(a.rt().pending_outbox() > 0, "la Session reste en file");
    assert!(a.rt().active(&g).is_none(), "le serveur est arrêté");
    assert_eq!(a.node.st.hearth_leave(&id, false).await.unwrap_err(), LeaveError::OutboxPending, "rejouable");
    assert_eq!(
        a.node.st.hearth_leave(&id, true).await.unwrap_err(),
        LeaveError::Unreachable,
        "force : personne n'a reçu le départ"
    );
    assert!(a.rt().state(&g).is_some() && dir.is_dir(), "toujours rien de supprimé");
    a.node.st.hearth_forget(&id).await.unwrap();
    assert!(a.rt().state(&g).is_none());
    assert!(!dir.exists());
    a.stop().await;
}

/// `force` : Bob est en ligne mais on choisit de ne pas attendre la file d'envoi : le départ aboutit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quitter_force_ne_attend_pas_la_file() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, _b) = (&peers[0], &peers[1]);
    a.node.st.hearth_play(&id).await.unwrap();
    a.close_game();
    a.node.st.hearth_leave(&id, true).await.unwrap();
    assert!(a.rt().state(&g).is_none());
    for p in &peers {
        p.stop().await;
    }
}

/// Invitations de groupe reçues (`on_invite`) : un ami qui n'est pas membre d'un groupe connu ne change pas sa clé ; au
/// plus 3 invitations par ami et par jour, une par groupe, la plus ancienne évincée au-delà de 16.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invitations_de_groupe_limitees_et_emetteur_membre_exige() {
    use p2p_lib::hearth::model::{PackPin, SignedOp};
    use p2p_lib::hearth::store::GroupKey;
    let (peers, g, _id) = group_of(&["Alice", "Bob"]).await;
    let a = &peers[0];
    let pack = PackPin {
        manifest_hash: "ab".repeat(32),
        minecraft: "1.21.1".into(),
        loader: core_lib::types::LoaderSpec { loader: core_lib::types::Loader::NeoForge, version: "21.1.77".into() },
    };
    let me: BTreeSet<[u8; 32]> = [a.key()].into();
    let sender = |_n: u8| {
        let dir = tempfile::tempdir().unwrap();
        let id = p2p_lib::identity::Identity::load_or_create(dir.path()).unwrap();
        (dir, id)
    };
    let invite_op =
        |id: &p2p_lib::identity::Identity, gid: GroupId| SignedOp::create(id, gid, "Autre", pack.clone(), &me).unwrap();

    // Groupe connu : l'émetteur doit être membre dans NOTRE état.
    let (_d, stranger) = sender(0);
    let known = a.rt().ops_after(&g, 0, 100);
    let r = a.rt().on_invite(stranger.public_key().to_bytes(), known, GroupKey::random());
    assert!(r.is_err(), "un non-membre ne renouvelle pas la clé d'un groupe connu");

    // 3 par ami et par jour ; une seule par groupe.
    let (_d1, s1) = sender(1);
    let k1 = s1.public_key().to_bytes();
    let same = GroupId::random();
    a.rt().on_invite(k1, vec![invite_op(&s1, same)], GroupKey::random()).unwrap();
    a.rt().on_invite(k1, vec![invite_op(&s1, same)], GroupKey::random()).unwrap();
    assert_eq!(a.rt().invites().len(), 1, "une invitation par groupe");
    a.rt().on_invite(k1, vec![invite_op(&s1, GroupId::random())], GroupKey::random()).unwrap();
    let e = a.rt().on_invite(k1, vec![invite_op(&s1, GroupId::random())], GroupKey::random()).unwrap_err();
    assert!(e.contains("trop"), "{e}");
    assert_eq!(a.rt().invites().len(), 2);

    // File pleine (16) : la plus ancienne est évincée.
    let mut dirs = Vec::new();
    let mut first = None;
    for i in 0..6 {
        let (d, s) = sender(10 + i);
        for _ in 0..3 {
            let gid = GroupId::random();
            first.get_or_insert(gid.to_hex());
            a.rt().on_invite(s.public_key().to_bytes(), vec![invite_op(&s, gid)], GroupKey::random()).unwrap();
        }
        dirs.push(d);
    }
    let list = a.rt().invites();
    assert_eq!(list.len(), 16);
    assert!(!list.iter().any(|i| Some(&i.group_id) == first.as_ref()), "la plus ancienne est évincée");
    assert!(!list.iter().any(|i| i.group_id == same.to_hex()), "les premières invitations aussi");
    for p in &peers {
        p.stop().await;
    }
}
