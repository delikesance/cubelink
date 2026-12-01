//! Nœuds de test et utilitaires partagés par les scénarios du protocole d'ami.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::types::{FriendRequest, VerifyCode};
use iroh::endpoint::{presets, Connection, RecvStream, SendStream};
use iroh::{Endpoint, RelayMode, SecretKey};

use crate::friend_code;
use crate::friend_proto::wire::{encode, read_frame, write_frame, Body, Msg};
use crate::friend_proto::{EventSink, FriendConfig, FriendEvent, FriendService, ALPN};
use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::util::lock;

pub(super) type Events = Arc<Mutex<Vec<FriendEvent>>>;

/// Annuaire partagé par tous les nœuds de test : le code ne porte que la clé, l'adresse se trouve ici.
pub(super) fn test_book() -> iroh::address_lookup::MemoryLookup {
    static BOOK: std::sync::LazyLock<iroh::address_lookup::MemoryLookup> =
        std::sync::LazyLock::new(iroh::address_lookup::MemoryLookup::new);
    BOOK.clone()
}

pub(super) struct Node {
    pub(super) _dir: tempfile::TempDir,
    pub(super) ident: Arc<Identity>,
    pub(super) ep: Endpoint,
    pub(super) db: Arc<FriendsDb>,
    pub(super) svc: FriendService,
    pub(super) events: Events,
    pub(super) code: String,
}

impl Node {
    pub(super) async fn new(name: &str) -> Node {
        Self::with_config(name, FriendConfig { io_timeout: Duration::from_secs(5), ..FriendConfig::default() }).await
    }

    pub(super) async fn with_config(name: &str, cfg: FriendConfig) -> Node {
        Self::build(name, cfg, true).await
    }

    /// Nœud absent de l'annuaire de test : personne ne le trouve par sa clé tant qu'il n'y est pas ajouté.
    pub(super) async fn unlisted(name: &str) -> Node {
        Self::build(name, FriendConfig { io_timeout: Duration::from_secs(5), ..FriendConfig::default() }, false).await
    }

    pub(super) async fn build(name: &str, cfg: FriendConfig, listed: bool) -> Node {
        let dir = tempfile::tempdir().unwrap();
        let ident = Arc::new(Identity::load_or_create(dir.path()).unwrap());
        let secret: [u8; 32] = std::fs::read(dir.path().join("identity.key")).unwrap().try_into().unwrap();
        let ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .secret_key(SecretKey::from_bytes(&secret))
            .address_lookup(test_book())
            .bind()
            .await
            .unwrap();
        assert_eq!(ep.id().as_bytes(), &ident.public_key().to_bytes());
        if listed {
            test_book().add_endpoint_info(ep.addr());
        }
        let db = Arc::new(FriendsDb::open_in_memory().unwrap());
        let events: Events = Arc::default();
        let ev = events.clone();
        let sink: EventSink = Arc::new(move |e| lock(&ev).push(e));
        let svc = FriendService::start_with_config(ep.clone(), ident.clone(), db.clone(), sink, cfg).unwrap();
        svc.set_name(name).unwrap();
        let code = friend_code::encode(&friend_code::FriendCodePayload {
            public_key: ident.public_key().to_bytes(),
            token: svc.code_token(),
        });
        Node { _dir: dir, ident, ep, db, svc, events, code }
    }

    /// Code ami de ce nœud pour un jeton donné.
    pub(super) fn code_with(&self, token: friend_code::Token) -> String {
        friend_code::encode(&friend_code::FriendCodePayload { public_key: self.pk(), token })
    }
    pub(super) fn pk(&self) -> [u8; 32] {
        self.ident.public_key().to_bytes()
    }
    pub(super) fn hex(&self) -> String {
        self.ident.public_key_hex()
    }
    pub(super) fn events(&self) -> Vec<FriendEvent> {
        lock(&self.events).clone()
    }
    pub(super) async fn wait_event(&self, f: impl Fn(&FriendEvent) -> bool) -> FriendEvent {
        for _ in 0..200 {
            if let Some(e) = self.events().into_iter().find(|e| f(e)) {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("événement attendu non reçu");
    }
    pub(super) async fn raw(&self, target: &Node) -> (Connection, SendStream, RecvStream) {
        let c = self.ep.connect(target.ep.addr(), ALPN).await.unwrap();
        let (s, r) = c.open_bi().await.unwrap();
        (c, s, r)
    }
    pub(super) fn msg(&self, to: &[u8; 32], ts: u64, body: Body) -> Vec<u8> {
        encode(&Msg { from: self.pk(), to: *to, ts, body }, &self.ident)
    }
}

pub(super) async fn send_raw(s: &mut SendStream, frame: &[u8]) {
    let _ = write_frame(s, frame).await;
}

// --- composition répétée et demandes croisées ---

/// Code court (sans adresse) du nœud : il ne se joint que par un service de découverte.
pub(super) fn short_code(n: &Node) -> String {
    friend_code::encode(&friend_code::FriendCodePayload { public_key: n.pk(), token: n.svc.code_token() })
}

pub(super) fn quick(dial: Duration) -> FriendConfig {
    FriendConfig { io_timeout: Duration::from_secs(2), dial_window: dial, ..FriendConfig::default() }
}

pub(super) async fn try_read(r: &mut RecvStream) -> Option<Vec<u8>> {
    read_frame(r, Duration::from_secs(2)).await.ok()
}

pub(super) fn nothing_happened(n: &Node) {
    assert!(n.events().is_empty());
    assert_eq!(n.db.request_count().unwrap(), 0);
    assert!(n.db.list_friends().unwrap().is_empty());
}

pub(super) fn orphan_request(pk: &str) -> FriendRequest {
    FriendRequest {
        public_key: pk.into(),
        name: "Alice".into(),
        verify_code: VerifyCode("AAAA · BBBB · CCCC · DDDD".into()),
        received_at: 1,
    }
}

/// Redémarre le service d'un nœud sur la même base (comme un relancement de l'application).
pub(super) async fn restart(n: &Node) -> (FriendService, Events) {
    n.svc.shutdown().await;
    let events: Events = Arc::default();
    let ev = events.clone();
    let sink: EventSink = Arc::new(move |e| lock(&ev).push(e));
    let svc = FriendService::start_with_config(
        n.ep.clone(),
        n.ident.clone(),
        n.db.clone(),
        sink,
        FriendConfig { io_timeout: Duration::from_secs(5), ..FriendConfig::default() },
    )
    .unwrap();
    (svc, events)
}
