//! Cycle de vie d'une demande : redémarrage, annulation, expirations, fermeture du flux.

use std::time::Duration;

use core_lib::types::Error;

use super::support::{orphan_request, restart, send_raw, try_read, Node};
use crate::friend_proto::wire::{commitment, decode, random32, session_id, Body};
use crate::friend_proto::{FriendConfig, FriendEvent};
use crate::friends_db::Direction;
use crate::util::now_secs;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_orphaned_by_restart_is_purged() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    assert_eq!(b.db.request_count().unwrap(), 1);
    // B quitte sans décider puis relance : la demande ne peut plus être décidée, elle disparaît.
    let (svc2, _) = restart(&b).await;
    assert_eq!(b.db.request_count().unwrap(), 0);
    // Un refus tardif (carte déjà affichée) réussit quand même.
    svc2.refuse(&a.hex()).await.unwrap();
    svc2.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refuse_and_accept_tolerate_orphan_row() {
    let b = Node::new("Bob").await;
    let pk = "a".repeat(64);
    b.db.upsert_request(&orphan_request(&pk), Direction::In).unwrap();
    b.svc.refuse(&pk).await.unwrap();
    assert_eq!(b.db.request_count().unwrap(), 0);

    b.db.upsert_request(&orphan_request(&pk), Direction::In).unwrap();
    let err = b.svc.accept(&pk).await.unwrap_err();
    assert!(err.to_string().contains("a expiré"), "{err}");
    assert!(!err.to_string().contains(&pk));
    assert_eq!(b.db.request_count().unwrap(), 0);
    assert!(b.db.list_friends().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_request_removes_it_at_peer_and_frees_the_slot() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    // Sans annulation, le pair est tenu.
    assert!(a.svc.send_request(&b.code).await.unwrap_err().to_string().contains("déjà en cours"));

    assert!(a.svc.cancel_request(&b.hex()));
    // La demande disparaît chez B, sans événement chez A.
    b.wait_event(|e| matches!(e, FriendEvent::RequestRemoved(k) if *k == a.hex())).await;
    assert_eq!(b.db.request_count().unwrap(), 0);
    // Le pair est libre tout de suite : nouvelle demande acceptée, puis acceptée par B.
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    b.svc.accept(&a.hex()).await.unwrap();
    a.wait_event(|e| matches!(e, FriendEvent::Accepted(_))).await;
    assert!(a.db.is_friend(&b.hex()).unwrap());
    let evs = a.events();
    assert!(!evs.iter().any(|e| matches!(e, FriendEvent::Refused(_) | FriendEvent::Expired(_))), "{evs:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_request_without_pending_is_a_noop() {
    let a = Node::new("Alice").await;
    assert!(!a.svc.cancel_request(&"b".repeat(64)));
    assert!(!a.svc.cancel_request("pas une clé"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_guard_of_cancelled_request_keeps_the_new_one() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    assert!(a.svc.cancel_request(&b.hex()));
    a.svc.send_request(&b.code).await.unwrap();
    // Laisse la tâche de l'ancienne demande finir (son OutGuard se libère) : la nouvelle reste tenue.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(a.svc.send_request(&b.code).await.unwrap_err().to_string().contains("déjà en cours"));
    assert!(a.svc.cancel_request(&b.hex()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusal_is_reported_and_frees_the_slot() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    b.svc.refuse(&a.hex()).await.unwrap();
    a.wait_event(|e| matches!(e, FriendEvent::Refused(k) if *k == b.hex())).await;
    for _ in 0..40 {
        if !a.svc.cancel_request(&b.hex()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    a.svc.send_request(&b.code).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unanswered_request_expires_on_requester_side() {
    let a = Node::new("Alice").await;
    let b = Node::with_config(
        "Bob",
        FriendConfig {
            io_timeout: Duration::from_secs(5),
            decision_ttl: Duration::from_millis(400),
            ..FriendConfig::default()
        },
    )
    .await;
    a.svc.send_request(&b.code).await.unwrap();
    a.wait_event(|e| matches!(e, FriendEvent::Expired(k) if *k == b.hex())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decision_ttl_removes_request_and_emits_event() {
    let a = Node::new("Alice").await;
    let b = Node::with_config(
        "Bob",
        FriendConfig {
            io_timeout: Duration::from_secs(5),
            decision_ttl: Duration::from_millis(400),
            ..FriendConfig::default()
        },
    )
    .await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    b.wait_event(|e| matches!(e, FriendEvent::RequestRemoved(k) if *k == a.hex())).await;
    assert_eq!(b.db.request_count().unwrap(), 0);
    b.svc.refuse(&a.hex()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_stream_removes_request_and_emits_event() {
    let b = Node::new("Bob").await;
    let x = Node::new("Eve").await;
    let (c, mut s, mut r) = x.raw(&b).await;
    let nonce = random32();
    send_raw(
        &mut s,
        &x.msg(
            &b.pk(),
            now_secs(),
            Body::Request { name: "Eve".into(), commit: commitment(&x.pk(), &nonce), token: b.svc.code_token() },
        ),
    )
    .await;
    let m = decode(&try_read(&mut r).await.unwrap()).unwrap();
    let Body::Commit { commit_b, commit_a } = m.body else { panic!("COMMIT attendu") };
    let session = session_id(&commit_a, &commit_b);
    send_raw(&mut s, &x.msg(&b.pk(), now_secs(), Body::Reveal { session, nonce })).await;
    try_read(&mut r).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    // Eve ferme son flux avant toute décision.
    drop((s, r));
    c.close(0u32.into(), b"bye");
    b.wait_event(|e| matches!(e, FriendEvent::RequestRemoved(k) if *k == x.hex())).await;
    assert_eq!(b.db.request_count().unwrap(), 0);
    assert!(matches!(b.svc.accept(&x.hex()).await, Err(Error::Other(_))));
}
