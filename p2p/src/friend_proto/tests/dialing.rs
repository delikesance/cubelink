//! Composition de l'ami : reprises, injoignable, annulation, demandes croisées.

use std::sync::Arc;
use std::time::Duration;

use super::support::{quick, short_code, Node};
use crate::friend_proto::FriendEvent;
use crate::util::lock;

/// L'ami n'est pas joignable au premier essai (adresse inconnue) : la demande recompose jusqu'à le joindre.
#[tokio::test]
async fn dial_retries_until_peer_becomes_reachable() {
    let a = Node::with_config("A", quick(Duration::from_secs(30))).await;
    let b = Node::unlisted("B").await;
    let book = iroh::address_lookup::MemoryLookup::new();
    a.ep.address_lookup().unwrap().add(book.clone());
    let code = short_code(&b);
    let send = tokio::spawn(async move {
        let r = a.svc.send_request(&code).await;
        (a, r)
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!send.is_finished(), "la demande recompose au lieu d'échouer");
    book.add_endpoint_info(b.ep.addr());
    let (_a, r) = tokio::time::timeout(Duration::from_secs(20), send).await.unwrap().unwrap();
    r.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
}

/// Ami jamais joignable : après la fenêtre de composition, un message clair (pas « délai dépassé »).
#[tokio::test]
async fn unreachable_peer_gets_a_clear_message() {
    let a = Node::with_config("A", quick(Duration::from_secs(2))).await;
    let ghost = Node::unlisted("Fantôme").await;
    let code = short_code(&ghost);
    ghost.ep.close().await;
    let start = std::time::Instant::now();
    let e = a.svc.send_request(&code).await.unwrap_err().to_string();
    assert!(e.contains("injoignable"), "{e}");
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    assert!(!lock(&a.svc.shared.state).outgoing.contains_key(&ghost.hex()), "pair libéré");
}

/// Annuler pendant la composition l'arrête tout de suite.
#[tokio::test]
async fn cancel_stops_dialing() {
    let a = Arc::new(Node::with_config("A", quick(Duration::from_secs(60))).await);
    let ghost = Node::unlisted("Fantôme").await;
    let (code, key) = (short_code(&ghost), ghost.hex());
    let a2 = a.clone();
    let send = tokio::spawn(async move { a2.svc.send_request(&code).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(a.svc.cancel_request(&key));
    // Moins que le délai d'une tentative (2 s) : la tentative en cours est interrompue.
    let e = tokio::time::timeout(Duration::from_secs(1), send).await.unwrap().unwrap().unwrap_err().to_string();
    assert!(e.contains("annulée"), "{e}");
}

/// Les deux amis s'ajoutent en même temps : une seule demande survit, l'autre côté la reçoit et l'accepte.
#[tokio::test]
async fn crossed_requests_keep_exactly_one() {
    let a = Arc::new(Node::new("A").await);
    let b = Arc::new(Node::new("B").await);
    let (ca, cb) = (b.code.clone(), a.code.clone());
    let (a2, b2) = (a.clone(), b.clone());
    let (ra, rb) = tokio::join!(
        tokio::spawn(async move { a2.svc.send_request(&ca).await }),
        tokio::spawn(async move { b2.svc.send_request(&cb).await }),
    );
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    assert!(ra.is_ok() != rb.is_ok(), "une seule demande survit : {ra:?} / {rb:?}");
    let (winner, loser, lost) = if ra.is_ok() { (&a, &b, rb) } else { (&b, &a, ra) };
    assert!(lost.unwrap_err().to_string().contains("en même temps"));
    let req = loser.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    let FriendEvent::IncomingRequest(req) = req else { unreachable!() };
    assert_eq!(req.public_key, winner.hex());
    assert!(!winner.events().iter().any(|e| matches!(e, FriendEvent::IncomingRequest(_))), "{:?}", winner.events());
    loser.svc.accept(&winner.hex()).await.unwrap();
    winner.wait_event(|e| matches!(e, FriendEvent::Accepted(_))).await;
    assert!(winner.db.is_friend(&loser.hex()).unwrap() && loser.db.is_friend(&winner.hex()).unwrap());
}
