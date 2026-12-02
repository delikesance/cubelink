//! Rejoindre un ami plusieurs fois : les touches et options du joueur (options.txt) ne repartent pas à zéro.
//! Chaque « Rejoindre » crée une instance invitée neuve ; ses réglages personnels viennent de la précédente.

use std::time::Duration;

use core_lib::types::TransferPhase;
use cubelink_app::p2p_backend::P2pBackend;

mod common;
use common::{allow, befriend, world, Node};

async fn join_done(guest: &Node, host_key: &str) {
    let before = guest.progress().len();
    let plan = guest.st.join_plan(host_key).await.unwrap();
    guest.st.join_start(host_key, None, &plan.manifest_hash, true).await.unwrap();
    for _ in 0..300 {
        if let Some(t) =
            guest.progress()[before..].iter().find(|p| matches!(p.phase, TransferPhase::Done | TransferPhase::Failed))
        {
            assert_eq!(t.phase, TransferPhase::Done, "{t:?}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("transfert non terminé");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejoindre_de_nouveau_garde_les_touches_et_options() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let host = Node::start(da.path(), "Hote").await;
    let guest = Node::start(db.path(), "Invite").await;
    befriend(&guest, &host).await;
    let id = world(&host);
    host.be.host_start_sharing(id, 0).await.unwrap();
    allow(&host, &guest);

    join_done(&guest, &host.key()).await;
    let first = guest.st.instances.list().into_iter().next().expect("instance invitée").id;
    let first_dir = guest.st.instances.game_dir(&first).unwrap();
    std::fs::write(first_dir.join("options.txt"), "key_key.jump:key.keyboard.v\nfov:0.5\n").unwrap();

    join_done(&guest, &host.key()).await;
    let ids: Vec<String> = guest.st.instances.list().into_iter().map(|i| i.id).collect();
    for i in &ids {
        let options = std::fs::read_to_string(guest.st.instances.game_dir(i).unwrap().join("options.txt"));
        assert_eq!(
            options.ok().as_deref(),
            Some("key_key.jump:key.keyboard.v\nfov:0.5\n"),
            "instance {i} parmi {ids:?}"
        );
    }
    host.be.shutdown().await;
    guest.be.shutdown().await;
}
