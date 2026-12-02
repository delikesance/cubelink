//! Limites anti-spam et créneaux de poignée de main.

use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream};

use super::support::{nothing_happened, send_raw, try_read, Node};
use crate::friend_proto::wire::{commitment, decode, random32, session_id, Body};
use crate::friend_proto::{FriendConfig, FriendEvent};
use crate::util::now_secs;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anti_spam_limits() {
    let cfg = FriendConfig {
        max_requests_per_peer: 2,
        max_pending_total: 2,
        io_timeout: Duration::from_secs(5),
        ..FriendConfig::default()
    };
    let b = Node::with_config("Bob", cfg).await;
    let x = Node::new("Eve").await;
    // Par pair : 2 tentatives passent, la 3e est ignorée.
    for i in 0..3 {
        let f = x.msg(
            &b.pk(),
            now_secs(),
            Body::Request { name: "Eve".into(), commit: random32(), token: b.svc.code_token() },
        );
        let (c, mut s, mut r) = x.raw(&b).await;
        send_raw(&mut s, &f).await;
        assert_eq!(try_read(&mut r).await.is_some(), i < 2, "tentative {i}");
        c.close(0u32.into(), b"");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    // Total : deux pairs retiennent la capacité, un troisième est ignoré.
    let cfg = FriendConfig { max_pending_total: 2, io_timeout: Duration::from_secs(5), ..FriendConfig::default() };
    let b = Node::with_config("Bob", cfg).await;
    let mut held = Vec::new();
    for _ in 0..2 {
        let p = Node::new("P").await;
        let (c, mut s, mut r) = p.raw(&b).await;
        send_raw(
            &mut s,
            &p.msg(
                &b.pk(),
                now_secs(),
                Body::Request { name: "P".into(), commit: random32(), token: b.svc.code_token() },
            ),
        )
        .await;
        assert!(try_read(&mut r).await.is_some());
        held.push((p, c, s, r));
    }
    let late = Node::new("Late").await;
    let (_c, mut s, mut r) = late.raw(&b).await;
    send_raw(
        &mut s,
        &late.msg(
            &b.pk(),
            now_secs(),
            Body::Request { name: "L".into(), commit: random32(), token: b.svc.code_token() },
        ),
    )
    .await;
    assert!(try_read(&mut r).await.is_none());
    nothing_happened(&b);
}

/// Fait l'échange REQUEST/COMMIT/REVEAL/REVEAL complet avec une identité neuve et garde la connexion ouverte
/// (demande en attente de décision côté `b`). `None` si `b` ferme ou ignore avant la fin.
async fn pending_request(b: &Node, name: &str) -> Option<(Node, Connection, SendStream, RecvStream)> {
    let p = Node::new(name).await;
    let nonce = random32();
    let (c, mut s, mut r) = p.raw(b).await;
    send_raw(
        &mut s,
        &p.msg(
            &b.pk(),
            now_secs(),
            Body::Request { name: name.into(), commit: commitment(&p.pk(), &nonce), token: b.svc.code_token() },
        ),
    )
    .await;
    let m = decode(&try_read(&mut r).await?).ok()?;
    let Body::Commit { commit_a, commit_b } = m.body else { return None };
    let session = session_id(&commit_a, &commit_b);
    send_raw(&mut s, &p.msg(&b.pk(), now_secs(), Body::Reveal { session, nonce })).await;
    try_read(&mut r).await?;
    Some((p, c, s, r))
}

/// Les demandes en attente de décision ne tiennent pas le créneau de poignée de main (2 ici) : une
/// 3e poignée de main aboutit, et c'est `max_pending_total` (3) qui borne les demandes en attente.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_requests_do_not_hold_handshake_slots() {
    let cfg = FriendConfig {
        max_concurrent_handshakes: 2,
        max_pending_total: 3,
        io_timeout: Duration::from_secs(5),
        ..FriendConfig::default()
    };
    let b = Node::with_config("Bob", cfg).await;
    let mut held = Vec::new();
    for i in 0..3 {
        let h = pending_request(&b, &format!("P{i}")).await;
        assert!(h.is_some(), "demande {i} aboutie malgré les précédentes en attente");
        held.push(h);
        b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await;
    }
    assert_eq!(b.db.request_count().unwrap(), 3);
    // 4e : refusée par `max_pending_total`, pas par le créneau de poignée de main.
    assert!(pending_request(&b, "P3").await.is_none(), "max_pending_total atteint");
    assert_eq!(b.db.request_count().unwrap(), 3);
    // Le créneau est libre : une demande en attente se décide normalement.
    let first = held[0].as_ref().unwrap().0.hex();
    b.svc.refuse(&first).await.unwrap();
}
