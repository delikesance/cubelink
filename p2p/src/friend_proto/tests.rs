use super::*;
use iroh::endpoint::presets;
use iroh::{RelayMode, SecretKey};

type Events = Arc<Mutex<Vec<FriendEvent>>>;

/// Annuaire partagé par tous les nœuds de test : le code ne porte que la clé, l'adresse se trouve ici.
fn test_book() -> iroh::address_lookup::MemoryLookup {
    static BOOK: std::sync::LazyLock<iroh::address_lookup::MemoryLookup> =
        std::sync::LazyLock::new(iroh::address_lookup::MemoryLookup::new);
    BOOK.clone()
}

struct Node {
    _dir: tempfile::TempDir,
    ident: Arc<Identity>,
    ep: Endpoint,
    db: Arc<FriendsDb>,
    svc: FriendService,
    events: Events,
    code: String,
}

impl Node {
    async fn new(name: &str) -> Node {
        Self::with_config(name, FriendConfig { io_timeout: Duration::from_secs(5), ..FriendConfig::default() }).await
    }

    async fn with_config(name: &str, cfg: FriendConfig) -> Node {
        Self::build(name, cfg, true).await
    }

    /// Nœud absent de l'annuaire de test : personne ne le trouve par sa clé tant qu'il n'y est pas ajouté.
    async fn unlisted(name: &str) -> Node {
        Self::build(name, FriendConfig { io_timeout: Duration::from_secs(5), ..FriendConfig::default() }, false).await
    }

    async fn build(name: &str, cfg: FriendConfig, listed: bool) -> Node {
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
    fn code_with(&self, token: friend_code::Token) -> String {
        friend_code::encode(&friend_code::FriendCodePayload { public_key: self.pk(), token })
    }
    fn pk(&self) -> [u8; 32] {
        self.ident.public_key().to_bytes()
    }
    fn hex(&self) -> String {
        self.ident.public_key_hex()
    }
    fn events(&self) -> Vec<FriendEvent> {
        lock(&self.events).clone()
    }
    async fn wait_event(&self, f: impl Fn(&FriendEvent) -> bool) -> FriendEvent {
        for _ in 0..200 {
            if let Some(e) = self.events().into_iter().find(|e| f(e)) {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("événement attendu non reçu");
    }
    async fn raw(&self, target: &Node) -> (Connection, SendStream, RecvStream) {
        let c = self.ep.connect(target.ep.addr(), ALPN).await.unwrap();
        let (s, r) = c.open_bi().await.unwrap();
        (c, s, r)
    }
    fn msg(&self, to: &[u8; 32], ts: u64, body: Body) -> Vec<u8> {
        encode(&Msg { from: self.pk(), to: *to, ts, body }, &self.ident)
    }
}

async fn send_raw(s: &mut SendStream, frame: &[u8]) {
    let _ = write_frame(s, frame).await;
}

// --- composition répétée et demandes croisées ---

/// Code court (sans adresse) du nœud : il ne se joint que par un service de découverte.
fn short_code(n: &Node) -> String {
    friend_code::encode(&friend_code::FriendCodePayload { public_key: n.pk(), token: n.svc.code_token() })
}

fn quick(dial: Duration) -> FriendConfig {
    FriendConfig { io_timeout: Duration::from_secs(2), dial_window: dial, ..FriendConfig::default() }
}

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

async fn try_read(r: &mut RecvStream) -> Option<Vec<u8>> {
    read_frame(r, Duration::from_secs(2)).await.ok()
}

fn nothing_happened(n: &Node) {
    assert!(n.events().is_empty());
    assert_eq!(n.db.request_count().unwrap(), 0);
    assert!(n.db.list_friends().unwrap().is_empty());
}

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

fn orphan_request(pk: &str) -> FriendRequest {
    FriendRequest {
        public_key: pk.into(),
        name: "Alice".into(),
        verify_code: VerifyCode("AAAA · BBBB · CCCC · DDDD".into()),
        received_at: 1,
    }
}

/// Redémarre le service d'un nœud sur la même base (comme un relancement de l'application).
async fn restart(n: &Node) -> (FriendService, Events) {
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
