//! Encodage et décodage des messages.

use core_lib::types::Error;

use crate::friend_proto::wire::{commitment, decode, encode, Body, Msg};
use crate::friend_proto::{MAX_FRAME, SIG_LEN};
use crate::identity::Identity;

#[test]
fn codec_roundtrip_and_tamper() {
    let d = tempfile::tempdir().unwrap();
    let id = Identity::load_or_create(d.path()).unwrap();
    let m = Msg {
        from: id.public_key().to_bytes(),
        to: [3; 32],
        ts: 42,
        body: Body::Decision { session: [1; 32], accept: true, name: "Bob".into() },
    };
    let f = encode(&m, &id);
    assert_eq!(decode(&f).unwrap(), m);
    // Le jeton est dans le corps signé : un octet modifié invalide la signature.
    let req = Msg {
        from: m.from,
        to: [3; 32],
        ts: 42,
        body: Body::Request { name: "Bob".into(), commit: [2; 32], token: [7; 16] },
    };
    let rf = encode(&req, &id);
    assert_eq!(decode(&rf).unwrap(), req);
    let token_at = rf.len() - SIG_LEN - 16;
    for i in token_at..token_at + 16 {
        let mut g = rf.clone();
        g[i] ^= 1;
        assert!(matches!(decode(&g), Err(Error::Auth(_))), "octet de jeton {i}");
    }
    let old =
        Msg { from: m.from, to: [3; 32], ts: 42, body: Body::LegacyRequest { name: "Bob".into(), commit: [2; 32] } };
    assert_eq!(decode(&encode(&old, &id)).unwrap(), old);
    for i in 0..f.len() {
        let mut g = f.clone();
        g[i] ^= 0x80;
        assert!(decode(&g).is_err(), "octet {i}");
    }
    assert!(decode(&f[..f.len() - 1]).is_err());
    assert!(decode(&[]).is_err());
    assert!(decode(&vec![0u8; MAX_FRAME + 1]).is_err());
    // Commitment lié à la clé : même nonce, autre clé -> autre engagement.
    assert_ne!(commitment(&[1; 32], &[5; 32]), commitment(&[2; 32], &[5; 32]));
}
