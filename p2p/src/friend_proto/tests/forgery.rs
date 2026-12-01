//! Messages falsifiés, rejoués ou trompeurs : toujours rejetés.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use core_lib::types::Error;
use iroh::endpoint::{presets, Connection};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, RelayMode, SecretKey};

use super::support::{nothing_happened, send_raw, test_book, try_read, Node};
use crate::friend_code;
use crate::friend_proto::wire::{commitment, decode, encode, random32, read_frame, session_id, write_frame, Body, Msg};
use crate::friend_proto::{FriendEvent, ALPN, HEADER_LEN, MAX_FRAME, MAX_SKEW_SECS};
use crate::identity::Identity;
use crate::util::now_secs;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forged_signature_rejected() {
    let b = Node::new("Bob").await;
    let x = Node::new("Eve").await;
    let mut f =
        x.msg(&b.pk(), now_secs(), Body::Request { name: "Eve".into(), commit: random32(), token: b.svc.code_token() });
    let n = f.len();
    f[n - 1] ^= 1;
    let (_c, mut s, mut r) = x.raw(&b).await;
    send_raw(&mut s, &f).await;
    assert!(try_read(&mut r).await.is_none());
    // Corps modifié après signature.
    let mut g =
        x.msg(&b.pk(), now_secs(), Body::Request { name: "Eve".into(), commit: random32(), token: b.svc.code_token() });
    g[HEADER_LEN + 5] ^= 1;
    let (_c2, mut s2, mut r2) = x.raw(&b).await;
    send_raw(&mut s2, &g).await;
    assert!(try_read(&mut r2).await.is_none());
    nothing_happened(&b);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_message_rejected() {
    let b = Node::new("Bob").await;
    let x = Node::new("Eve").await;
    let (_c, mut s, mut r) = x.raw(&b).await;
    let _ = s.write_all(&(MAX_FRAME as u32 + 1).to_be_bytes()).await;
    let _ = s.write_all(&vec![7u8; MAX_FRAME + 1]).await;
    assert!(try_read(&mut r).await.is_none());
    assert!(write_frame(&mut s, &vec![0u8; MAX_FRAME + 1]).await.is_err());
    nothing_happened(&b);
    // Le service reste utilisable.
    x.svc.send_request(&b.code).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_and_stale_rejected() {
    let b = Node::new("Bob").await;
    let x = Node::new("Eve").await;
    let f =
        x.msg(&b.pk(), now_secs(), Body::Request { name: "Eve".into(), commit: random32(), token: b.svc.code_token() });
    let (c1, mut s1, mut r1) = x.raw(&b).await;
    send_raw(&mut s1, &f).await;
    assert!(try_read(&mut r1).await.is_some(), "première fois : COMMIT");
    c1.close(0u32.into(), b"");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_c2, mut s2, mut r2) = x.raw(&b).await;
    send_raw(&mut s2, &f).await;
    assert!(try_read(&mut r2).await.is_none(), "rejeu rejeté");
    // Horodatage trop ancien ou futur (signé correctement).
    for ts in [now_secs() - MAX_SKEW_SECS - 60, now_secs() + MAX_SKEW_SECS + 60] {
        let g = x.msg(&b.pk(), ts, Body::Request { name: "Eve".into(), commit: random32(), token: b.svc.code_token() });
        let (_c, mut s, mut r) = x.raw(&b).await;
        send_raw(&mut s, &g).await;
        assert!(try_read(&mut r).await.is_none(), "ts {ts}");
    }
    // Message destiné à un tiers.
    let other = [9u8; 32];
    let h =
        x.msg(&other, now_secs(), Body::Request { name: "Eve".into(), commit: random32(), token: b.svc.code_token() });
    let (_c, mut s, mut r) = x.raw(&b).await;
    send_raw(&mut s, &h).await;
    assert!(try_read(&mut r).await.is_none());
    nothing_happened(&b);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nonce_not_matching_commitment_rejected_by_responder() {
    let b = Node::new("Bob").await;
    let x = Node::new("Eve").await;
    let nonce = random32();
    let (_c, mut s, mut r) = x.raw(&b).await;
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
    let Body::Commit { commit_a, commit_b } = m.body else { panic!() };
    let session = session_id(&commit_a, &commit_b);
    // Révèle un autre nonce que celui engagé (grinding).
    send_raw(&mut s, &x.msg(&b.pk(), now_secs(), Body::Reveal { session, nonce: random32() })).await;
    assert!(try_read(&mut r).await.is_none());
    tokio::time::sleep(Duration::from_millis(200)).await;
    nothing_happened(&b);
}

#[derive(Clone)]
struct EvilResponder {
    ident: Arc<Identity>,
}
impl fmt::Debug for EvilResponder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EvilResponder")
    }
}
impl ProtocolHandler for EvilResponder {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let (mut s, mut r) = conn.accept_bi().await?;
        let me = self.ident.public_key().to_bytes();
        let m = decode(&read_frame(&mut r, Duration::from_secs(5)).await.unwrap()).unwrap();
        let Body::Request { commit, .. } = m.body else { return Ok(()) };
        let nonce_b = random32();
        let commit_b = commitment(&me, &nonce_b);
        let sign = |body| encode(&Msg { from: me, to: m.from, ts: now_secs(), body }, &self.ident);
        write_frame(&mut s, &sign(Body::Commit { commit_a: commit, commit_b })).await.unwrap();
        let _ = read_frame(&mut r, Duration::from_secs(5)).await;
        // Révèle un nonce différent de l'engagement.
        let session = session_id(&commit, &commit_b);
        let _ = write_frame(&mut s, &sign(Body::Reveal { session, nonce: random32() })).await;
        let _ = tokio::time::timeout(Duration::from_secs(3), conn.closed()).await;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nonce_not_matching_commitment_rejected_by_initiator() {
    let a = Node::new("Alice").await;
    let dir = tempfile::tempdir().unwrap();
    let ident = Arc::new(Identity::load_or_create(dir.path()).unwrap());
    let secret: [u8; 32] = std::fs::read(dir.path().join("identity.key")).unwrap().try_into().unwrap();
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(SecretKey::from_bytes(&secret))
        .bind()
        .await
        .unwrap();
    let _router = Router::builder(ep.clone()).accept(ALPN, EvilResponder { ident: ident.clone() }).spawn();
    test_book().add_endpoint_info(ep.addr());
    let code = friend_code::encode(&friend_code::FriendCodePayload {
        public_key: ident.public_key().to_bytes(),
        token: [9; friend_code::TOKEN_LEN],
    });
    let r = a.svc.send_request(&code).await;
    assert!(matches!(r, Err(Error::Integrity { .. })), "{r:?}");
    nothing_happened(&a);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simulated_mitm_gives_different_codes() {
    // A croit parler à B mais le code ami contient la clé de Mallory ; Mallory relaie vers B
    // avec sa propre identité : les deux victimes voient des codes différents.
    let a = Node::new("Alice").await;
    let m = Node::new("Mallory").await;
    let b = Node::new("Bob").await;
    let code_a = a.svc.send_request(&m.code).await.unwrap();
    let code_b = m.svc.send_request(&b.code).await.unwrap();
    let FriendEvent::IncomingRequest(req_b) = b.wait_event(|e| matches!(e, FriendEvent::IncomingRequest(_))).await
    else {
        unreachable!()
    };
    assert_eq!(req_b.verify_code, code_b);
    assert_ne!(code_a, req_b.verify_code);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_to_self_rejected() {
    let a = Node::new("Alice").await;
    let r = a.svc.send_request(&a.code).await;
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(a.svc.send_request("pas un code").await.is_err());
    nothing_happened(&a);
}

/// Ancien code `mcl1-` : message français clair, aucun réseau, rien d'enregistré.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_code_gets_a_clear_message() {
    let a = Node::new("Alice").await;
    let old = "mcl1-gaydamrqgayc2mbrgm2tqmjvgq4dambqgayd";
    let started = std::time::Instant::now();
    let e = a.svc.send_request(old).await.unwrap_err().to_string();
    assert!(e.contains("ancienne version de Cubelink") && e.contains("mcl2-"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(1), "aucune tentative réseau");
    nothing_happened(&a);
}
