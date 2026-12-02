//! Jeton du code ami : refus des codes périmés, demandes sans jeton.

use core_lib::types::Error;

use super::support::{nothing_happened, send_raw, try_read, Node};
use crate::friend_code;
use crate::friend_proto::wire::{closed_with, random32, Body};
use crate::friend_proto::{FriendEvent, STALE_CODE_MSG, TOKEN_REFUSED};
use crate::util::{lock, now_secs};

/// Cinq demandes périmées puis une valide : une demande refusée sur le jeton ne consomme pas le quota
/// par pair (3 par défaut), ne crée aucune ligne ni événement, et le demandeur reçoit un message clair.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_token_refused_with_clear_message_and_no_quota() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    let old_code = b.code.clone();
    let old_token = b.svc.code_token();
    let new_token = friend_code::new_token();
    b.svc.set_code_token(new_token);
    assert_ne!(old_token, new_token);
    for i in 0..5 {
        let e = a.svc.send_request(&old_code).await.unwrap_err();
        assert!(matches!(&e, Error::Other(m) if m == STALE_CODE_MSG), "essai {i} : {e:?}");
        assert!(e.to_string().contains("n'est plus valide"), "{e}");
    }
    nothing_happened(&b);
    assert!(lock(&b.svc.shared.state).attempts.is_empty(), "aucun quota consommé");
    assert!(lock(&b.svc.shared.state).seen.is_empty(), "aucune entrée « vu »");
    // Le code actuel passe, malgré les 5 refus précédents (le quota par pair est de 3).
    a.svc.send_request(&b.code_with(new_token)).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    b.svc.accept(&a.hex()).await.unwrap();
    assert!(b.db.is_friend(&a.hex()).unwrap());
}

/// Un code sans jeton valide ne passe pas non plus : REQUEST d'une ancienne version, ou jeton quelconque.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_request_and_unknown_token_are_closed_with_refusal_code() {
    let b = Node::new("Bob").await;
    let x = Node::new("Eve").await;
    let bad = [
        x.msg(&b.pk(), now_secs(), Body::LegacyRequest { name: "Eve".into(), commit: random32() }),
        x.msg(&b.pk(), now_secs(), Body::Request { name: "Eve".into(), commit: random32(), token: [0; 16] }),
    ];
    for f in bad {
        let (c, mut s, mut r) = x.raw(&b).await;
        send_raw(&mut s, &f).await;
        assert!(try_read(&mut r).await.is_none(), "aucun COMMIT");
        assert!(closed_with(&c, TOKEN_REFUSED).await, "fermeture applicative TOKEN_REFUSED");
    }
    nothing_happened(&b);
    assert!(lock(&b.svc.shared.state).attempts.is_empty());
}

/// Un ami déjà accepté n'est pas touché par la régénération : il reste ami des deux côtés, et une
/// nouvelle demande de sa part est traitée « déjà ami » AVANT le jeton (pas de fermeture TOKEN_REFUSED).
/// Une demande déjà admise et en attente reste décidable après le changement de jeton.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_change_does_not_touch_friends_nor_pending_requests() {
    let a = Node::new("Alice").await;
    let b = Node::new("Bob").await;
    let c = Node::new("Carol").await;
    a.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    c.svc.send_request(&b.code).await.unwrap();
    b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(r) if r.public_key == c.hex())).await;
    b.svc.accept(&a.hex()).await.unwrap();
    a.wait_event(|e| matches!(e, FriendEvent::Accepted(_))).await;

    b.svc.set_code_token(friend_code::new_token());
    assert!(a.db.is_friend(&b.hex()).unwrap() && b.db.is_friend(&a.hex()).unwrap());
    // Carol était déjà admise : sa demande reste décidable.
    b.svc.accept(&c.hex()).await.unwrap();
    assert!(b.db.is_friend(&c.hex()).unwrap());
    // Alice (déjà amie) renvoie une demande brute : « déjà ami », pas un refus de jeton.
    let (conn, mut s, mut r) = a.raw(&b).await;
    send_raw(
        &mut s,
        &a.msg(&b.pk(), now_secs(), Body::Request { name: "Alice".into(), commit: random32(), token: [1; 16] }),
    )
    .await;
    assert!(try_read(&mut r).await.is_none());
    assert!(!closed_with(&conn, TOKEN_REFUSED).await);
}
