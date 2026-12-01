//! Échange complet, acceptation et refus.

use std::sync::{Arc, Mutex};

use iroh::EndpointAddr;

use super::support::Node;
use crate::friend_proto::FriendEvent;
use crate::util::lock;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_exchange_then_accept() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    let code_a = a.svc.send_request(&b.code).await.unwrap();
    let ev = b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    let FriendEvent::IncomingRequest(req) = ev else { unreachable!() };
    assert_eq!(req.verify_code, code_a, "même code des deux côtés");
    assert_eq!((req.name.as_str(), req.public_key.as_str()), ("Alice", a.hex().as_str()));
    // Demande rangée, aucun ami avant acceptation.
    assert_eq!(b.db.request_count().unwrap(), 1);
    assert!(b.db.list_friends().unwrap().is_empty());
    assert!(a.db.list_friends().unwrap().is_empty());

    let friend = b.svc.accept(&a.hex()).await.unwrap();
    assert_eq!(friend.name, "Alice");
    a.wait_event(|e| matches!(e, FriendEvent::Accepted(_))).await;
    assert!(a.db.is_friend(&b.hex()).unwrap());
    assert_eq!(a.db.get_friend(&b.hex()).unwrap().unwrap().name, "Bob");
    assert!(b.db.is_friend(&a.hex()).unwrap());
    assert_eq!(b.db.request_count().unwrap(), 0);
    // Une fois amis, nouvelle demande refusée localement.
    assert!(a.svc.send_request(&b.code).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepted_requester_address_is_remembered_before_accept_returns() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    let got: Arc<Mutex<Vec<EndpointAddr>>> = Arc::default();
    let g2 = got.clone();
    b.svc.set_addr_sink(Arc::new(move |addr| lock(&g2).push(addr)));
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    // Avant la décision : rien n'est mémorisé.
    assert!(lock(&got).is_empty());
    b.svc.accept(&a.hex()).await.unwrap();
    let got = lock(&got).clone();
    assert_eq!(got.len(), 1, "une seule adresse, dès le retour de accept (sans attendre de sonde)");
    assert_eq!(got[0].id.as_bytes(), &a.pk());
    assert!(got[0].ip_addrs().next().is_some(), "au moins une IP du demandeur");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_requester_address_is_not_remembered() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    let got: Arc<Mutex<Vec<EndpointAddr>>> = Arc::default();
    let g2 = got.clone();
    b.svc.set_addr_sink(Arc::new(move |addr| lock(&g2).push(addr)));
    let _ = a.svc.send_request(&b.code).await;
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    b.svc.refuse(&a.hex()).await.unwrap();
    assert!(lock(&got).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusal_creates_no_friend() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    b.svc.refuse(&a.hex()).await.unwrap();
    a.wait_event(|e| matches!(e, FriendEvent::Refused(k) if *k == b.hex())).await;
    assert!(a.db.list_friends().unwrap().is_empty());
    assert!(b.db.list_friends().unwrap().is_empty());
    assert_eq!(b.db.request_count().unwrap(), 0);
    let err = b.svc.accept(&a.hex()).await.unwrap_err();
    assert!(err.to_string().contains("a expiré"), "{err}");
    assert!(b.db.list_friends().unwrap().is_empty());
}
