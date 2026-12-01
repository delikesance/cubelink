//! « Installer le modpack » d'un serveur de groupe, de bout en bout : nœuds loopback (relais désactivé), vrais handlers
//! iroh (canal de manifeste, transfert de « Rejoindre »), vrais magasins et dossiers sur le disque.
//!
//! Alice crée le groupe ; Bob et Chloé l'acceptent sans le modpack (`pack_missing`). Bob reçoit le modpack d'Alice,
//! qui ne partage aucune partie ; puis, Alice hors ligne, Chloé le reçoit de Bob, qui n'est pas son ami.

mod common;
use std::time::Duration;

use common::{befriend, wait_for, world, Node};
use core_lib::types::{HearthStateKind, TransferPhase};
use p2p_lib::hearth::model::GroupId;

fn enable(n: &Node) {
    n.st.hearth.set_enabled(true);
}

/// Accepte l'invitation au groupe : la carte attend le modpack.
async fn accept(n: &Node, g: &GroupId) {
    wait_for("invitation de groupe", 30, || n.st.hearth_invites().len() == 1).await;
    let inv = n.st.hearth_invites().remove(0);
    n.st.hearth_invite_accept(&inv.group_id).unwrap();
    assert_eq!(n.st.hearth.card(g).unwrap().state, HearthStateKind::PackMissing);
}

/// Plan depuis `from`, accord exigé s'il y a des fichiers à accepter, transfert, puis instance liée et fichiers reçus.
async fn install(n: &Node, g: &GroupId, from: &Node) -> String {
    let id = g.to_hex();
    n.st.hearth.probe_all().await;
    let plan = n.st.hearth_pack_plan(&id).await.unwrap();
    assert_eq!(plan.from.public_key, from.key());
    assert_eq!(plan.plan.manifest.name, "Les copains");
    let hash = plan.plan.manifest_hash.clone();
    let p = &plan.plan;
    if p.unknown_mods.len() + p.unknown_unchecked.len() + p.unknown_scripts.len() > 0 {
        let e = n.st.hearth_pack_install(&id, &from.key(), &hash, false).await.unwrap_err();
        assert!(e.contains("accord"), "{e}");
    }
    n.st.hearth_pack_install(&id, &from.key(), &hash, true).await.unwrap();
    wait_for("modpack installé", 60, || n.st.hearth.card(g).unwrap().instance_id.is_some()).await;
    wait_for("fin du transfert", 10, || n.progress().last().is_some_and(|p| p.phase == TransferPhase::Done)).await;
    let card = n.st.hearth.card(g).unwrap();
    assert_ne!(card.state, HearthStateKind::PackMissing);
    let gd = n.st.instances.game_dir(card.instance_id.as_deref().unwrap()).unwrap();
    assert_eq!(std::fs::read(gd.join("mods/a.jar")).unwrap(), vec![7u8; 5000]);
    assert_eq!(std::fs::read(gd.join("config/reglage.toml")).unwrap(), b"vitesse = 2");
    assert!(n.st.hearth_pack_plan(&id).await.unwrap_err().contains("déjà installé"));
    card.instance_id.unwrap()
}

/// Bob a déjà le même modpack dans une de ses instances : il est lié sans transfert ; une instance aux mods différents
/// n'est pas retenue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn une_instance_identique_ici_est_liee_sans_transfert() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (Node::start(da.path(), "Alice").await, Node::start(db.path(), "Bob").await);
    enable(&a);
    enable(&b);
    befriend(&a, &b).await;
    let card = a.st.hearth_create("Les copains", &world(&a), None, vec![b.key()]).await.unwrap();
    let g = GroupId::from_hex(&card.id).unwrap();
    accept(&b, &g).await;
    assert_eq!(b.st.hearth_pack_link_local(&card.id).await.unwrap(), None, "aucune instance ici");
    let other = world(&b);
    std::fs::write(b.st.instances.game_dir(&other).unwrap().join("mods/b.jar"), b"autre mod").unwrap();
    assert_eq!(b.st.hearth_pack_link_local(&card.id).await.unwrap(), None, "mods différents : pas retenue");
    let same = world(&b);
    assert_eq!(b.st.hearth_pack_link_local(&card.id).await.unwrap().as_deref(), Some("Monde"));
    assert_eq!(b.st.hearth.card(&g).unwrap().instance_id.as_deref(), Some(same.as_str()));
    assert!(b.progress().is_empty(), "aucun transfert");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn installer_le_modpack_du_groupe_depuis_un_membre_en_ligne() {
    let (da, db, dc) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b, c) = (
        Node::start(da.path(), "Alice").await,
        Node::start(db.path(), "Bob").await,
        Node::start(dc.path(), "Chloe").await,
    );
    for n in [&a, &b, &c] {
        enable(n);
    }
    befriend(&a, &b).await;
    befriend(&a, &c).await;
    let inst = world(&a);
    let gd = a.st.instances.game_dir(&inst).unwrap();
    std::fs::create_dir_all(gd.join("config")).unwrap();
    std::fs::write(gd.join("config/reglage.toml"), b"vitesse = 2").unwrap();
    let card = a.st.hearth_create("Les copains", &inst, None, vec![b.key(), c.key()]).await.unwrap();
    let g = GroupId::from_hex(&card.id).unwrap();
    accept(&b, &g).await;
    accept(&c, &g).await;

    // Hearth coupé chez Alice : elle ne sert pas le modpack.
    a.st.hearth.set_enabled(false);
    b.st.hearth.probe_all().await;
    assert!(b.st.hearth_pack_plan(&g.to_hex()).await.is_err());
    a.st.hearth.set_enabled(true);

    // Bob reçoit le modpack d'Alice, qui ne partage aucune partie.
    install(&b, &g, &a).await;

    // Alice hors ligne : Chloé le reçoit de Bob, qui n'est pas son ami.
    a.be.shutdown().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let received = install(&c, &g, &b).await;

    // Chloé retire le serveur de son PC : l'instance reçue, cachée de la liste, part avec lui.
    c.st.hearth_forget(&g.to_hex()).await.unwrap();
    assert!(c.st.instances.get(&received).is_err(), "instance reçue laissée sur le disque");
}
