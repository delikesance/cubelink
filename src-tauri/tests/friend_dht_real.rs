//! Réel (Internet) : deux applications s'ajoutent avec un code ami court (`mcl2-`), qui ne porte aucune adresse.
//! L'adresse de l'ami vient de la DHT Mainline (réseau BitTorrent), sans relais ni serveur du projet.
//! `cargo test -p cubelink --test friend_dht_real -- --ignored`
mod common;

use common::{wait_for, Node};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "réseau réel : DHT Mainline"]
async fn ajout_d_ami_par_code_court_via_la_dht() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = Node::start_dht(da.path(), "Alice").await;
    let b = Node::start_dht(db.path(), "Bob").await;
    let code = b.st.friend_my_code().0;
    assert!(code.starts_with("mcl2-"), "{code}");
    assert!(
        p2p_lib::friend_code::parse(&code).unwrap().addrs.is_empty(),
        "aucune adresse dans le code"
    );
    let started = std::time::Instant::now();
    a.st.friend_send_request(&code).await.unwrap();
    eprintln!("demande arrivée par la DHT en {:?}", started.elapsed());
    wait_for("demande chez B", 30, || {
        b.st.friend_requests(0, 10, None).unwrap().total == 1
    })
    .await;
    b.st.friend_accept(&a.key()).await.unwrap();
    wait_for("ami chez A", 30, || {
        a.st.friends.is_friend(&b.key()).unwrap()
    })
    .await;
    assert!(b.st.friends.is_friend(&a.key()).unwrap());
}
