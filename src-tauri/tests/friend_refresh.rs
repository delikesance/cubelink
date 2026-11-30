//! Adresse mémorisée d'un ami périmée : recoller son code ami (`friend_refresh_from_code`) le recontacte, l'endpoint
//! retrouve son adresse actuelle par sa clé (ici l'annuaire de test, la DHT en production) et l'ami revient en ligne,
//! sans le retirer.

use std::time::Duration;

use core_lib::types::Presence;
use p2p_lib::friends_db::{FriendsDb, PeerAddr};

mod common;
use common::{befriend, wait_for, Node};

impl Node {
    fn sees_online(&self, other: &str) -> bool {
        self.st.friend_list().unwrap().iter().any(|f| f.friend.public_key == other && f.presence == Presence::Online)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adresse_perimee_l_ami_est_retrouve_par_sa_cle() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // A sonde vite ; B ne sonde jamais A (sinon A réapprendrait l'adresse de B sans le correctif).
    let a = Node::start_with(da.path(), "Alice", Duration::from_millis(300)).await;
    let b = Node::start(db.path(), "Bob").await;
    let b_key = b.key();
    befriend(&a, &b).await;
    wait_for("B en ligne chez A", 20, || a.sees_online(&b_key)).await;

    // L'adresse de B chez A devient injoignable, en base ET en mémoire (A redémarre pour la relire).
    let db_path = a.st.paths.p2p.join("friends.db");
    a.be.shutdown().await;
    drop(a);
    let book = FriendsDb::open(&db_path).unwrap();
    book.set_friend_addr(&b_key, &PeerAddr { relay: None, addrs: vec!["127.0.0.1:1".into()] }).unwrap();
    book.close();
    drop(book);
    let a = Node::start_with(da.path(), "Alice", Duration::from_millis(300)).await;

    // Sans rien faire : sa seule adresse mémorisée ne répond pas, A le cherche par sa clé (annuaire) et le retrouve.
    wait_for("B retrouvé par sa clé malgré l'adresse périmée", 20, || a.sees_online(&b_key)).await;

    // Recoller son code ami (sa clé seule) le recontacte aussi, sans rien casser.
    let name = a.st.friend_refresh_from_code(&b.st.friend_my_code().0).unwrap();
    assert_eq!(name, "Bob");
    wait_for("B toujours en ligne chez A", 20, || a.sees_online(&b_key)).await;
    assert!(a.st.friends.is_friend(&b_key).unwrap(), "l'ami n'a jamais été retiré");

    b.be.shutdown().await;
    a.be.shutdown().await;
}
