use super::*;
use std::sync::atomic::AtomicUsize;

use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::RelayMode;

struct Friends(Mutex<Vec<PeerKey>>);

impl Friends {
    fn new(keys: Vec<PeerKey>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(keys)))
    }
}

impl FriendLookup for Friends {
    fn friend_keys(&self) -> Vec<PeerKey> {
        self.0.lock().unwrap().clone()
    }
    fn is_friend(&self, key: &PeerKey) -> bool {
        self.0.lock().unwrap().contains(key)
    }
}

fn key(n: u8) -> PeerKey {
    [n; 32]
}

fn collector() -> (EventSink, Arc<Mutex<Vec<PresenceEvent>>>) {
    let events: Arc<Mutex<Vec<PresenceEvent>>> = Arc::default();
    let e2 = Arc::clone(&events);
    (Arc::new(move |e| e2.lock().unwrap().push(e)), events)
}

fn fast_cfg() -> PresenceConfig {
    PresenceConfig {
        interval: Duration::from_secs(3600),
        // Large : en CI, nextest fait tourner d'autres binaires de test en même temps (charge CPU), et une sonde
        // locale à 500 ms y échouait parfois. Un pair arrêté coûte deux délais, soit quelques secondes de test.
        timeout: Duration::from_secs(2),
        failures_to_offline: 2,
        max_concurrent: 8,
    }
}

fn fake(pinger: PingFn, friends: Arc<dyn FriendLookup>, sink: EventSink, cfg: PresenceConfig) -> PresenceService {
    PresenceService::start_with(pinger, friends, sink, cfg, Arc::default(), Arc::default())
}

#[tokio::test]
async fn events_only_on_changes() {
    let answers = Arc::new(Mutex::new(Vec::<bool>::new()));
    let a2 = Arc::clone(&answers);
    let pinger: PingFn = Arc::new(move |_| {
        let a = a2.lock().unwrap().remove(0);
        Box::pin(async move { a.then_some(false) })
    });
    let (sink, events) = collector();
    let svc = fake(pinger, Friends::new(vec![]), sink, fast_cfg());
    // ok, ok, ko, ko, ko, ok, ko, ok : hors ligne seulement après 2 échecs consécutifs.
    *answers.lock().unwrap() = vec![true, true, false, false, false, true, false, true];
    let seq: Vec<Presence> = {
        let mut v = Vec::new();
        for _ in 0..8 {
            v.push(svc.probe_now(key(1)).await);
        }
        v
    };
    use Presence::{Offline as F, Online as N};
    assert_eq!(seq, [N, N, N, F, F, N, N, N]);
    let ev: Vec<Presence> = events.lock().unwrap().iter().map(|e| e.presence).collect();
    assert_eq!(ev, [N, F, N]);
    svc.stop().await;
}

#[tokio::test]
async fn en_jeu_retombe_a_faux_quand_l_ami_passe_hors_ligne() {
    let answers = Arc::new(Mutex::new(vec![Some(true), None, None]));
    let a2 = Arc::clone(&answers);
    let pinger: PingFn = Arc::new(move |_| {
        let a = a2.lock().unwrap().remove(0);
        Box::pin(async move { a })
    });
    let (sink, events) = collector();
    let svc = fake(pinger, Friends::new(vec![]), sink, fast_cfg());
    svc.probe_now(key(1)).await;
    assert!(svc.in_game(&key(1)));
    // Un seul échec : encore en ligne, donc encore en jeu (même seuil que la présence).
    assert_eq!(svc.probe_now(key(1)).await, Presence::Online);
    assert!(svc.in_game(&key(1)));
    assert_eq!(svc.probe_now(key(1)).await, Presence::Offline);
    assert!(!svc.in_game(&key(1)));
    let last = *events.lock().unwrap().last().unwrap();
    assert!(last.presence == Presence::Offline && !last.in_game);
    svc.stop().await;
}

#[tokio::test]
async fn timeout_counts_as_failure() {
    let pinger: PingFn = Arc::new(|_| Box::pin(std::future::pending()));
    let (sink, events) = collector();
    let cfg = PresenceConfig { timeout: Duration::from_millis(20), ..fast_cfg() };
    let svc = fake(pinger, Friends::new(vec![]), sink, cfg);
    assert_eq!(svc.probe_now(key(1)).await, Presence::Offline);
    assert!(events.lock().unwrap().is_empty());
    svc.stop().await;
}

#[tokio::test]
async fn concurrency_is_bounded() {
    let cur = Arc::new(AtomicUsize::new(0));
    let max = Arc::new(AtomicUsize::new(0));
    let (c2, m2) = (Arc::clone(&cur), Arc::clone(&max));
    let pinger: PingFn = Arc::new(move |_| {
        let (c, m) = (Arc::clone(&c2), Arc::clone(&m2));
        Box::pin(async move {
            let now = c.fetch_add(1, Ordering::SeqCst) + 1;
            m.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            c.fetch_sub(1, Ordering::SeqCst);
            Some(false)
        })
    });
    let keys: Vec<PeerKey> = (0..40u8).map(key).collect();
    let (sink, events) = collector();
    let svc = fake(pinger, Friends::new(keys.clone()), sink, fast_cfg());
    svc.probe_all().await;
    // Le tour de fond a aussi pu tourner en parallèle : la limite est globale (sémaphore).
    let peak = max.load(Ordering::SeqCst);
    assert!(peak <= 8, "pic de {peak} sondes simultanées");
    assert!(peak >= 2);
    let snap = svc.snapshot();
    assert_eq!(snap.len(), 40);
    assert!(snap.values().all(|p| *p == Presence::Online));
    assert_eq!(events.lock().unwrap().len(), 40);
    svc.stop().await;
}

#[tokio::test]
async fn periodic_rounds_and_clean_stop() {
    let token = Arc::new(());
    let calls = Arc::new(AtomicUsize::new(0));
    let (t2, c2) = (Arc::clone(&token), Arc::clone(&calls));
    let pinger: PingFn = Arc::new(move |_| {
        let _keep = Arc::clone(&t2);
        c2.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Some(false) })
    });
    let cfg = PresenceConfig { interval: Duration::from_millis(20), ..fast_cfg() };
    let (sink, events) = collector();
    let svc = fake(pinger, Friends::new(vec![key(1)]), sink, cfg);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(calls.load(Ordering::SeqCst) >= 3);
    assert_eq!(events.lock().unwrap().len(), 1, "un seul événement malgré plusieurs tours");
    svc.stop().await;
    let after = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(calls.load(Ordering::SeqCst), after, "plus aucune sonde après l'arrêt");
    drop(svc);
    assert_eq!(Arc::strong_count(&token), 1, "aucune tâche orpheline ne garde l'état");
}

async fn node(alpn_handler: Option<PresenceHandler>) -> (Endpoint, Option<Router>) {
    let ep = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let router = alpn_handler.map(|h| Router::builder(ep.clone()).accept(PRESENCE_ALPN, h).spawn());
    (ep, router)
}

#[tokio::test]
async fn iroh_friend_online_then_offline_and_stranger_ignored() {
    let (sink_a, _) = collector();
    let (sink_b, events_b) = collector();

    // A (serveur) : B est son ami. B (client) : A est son ami.
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let (ep_b, _) = node(None).await;
    let key_a = *ep_a.id().as_bytes();
    let key_b = *ep_b.id().as_bytes();

    let svc_a = PresenceService::start_with_config(
        ep_a.clone(),
        Friends::new(vec![key_b]),
        sink_a,
        PresenceConfig { interval: Duration::from_secs(3600), ..fast_cfg() },
    );
    let router_a = Router::builder(ep_a.clone()).accept(PRESENCE_ALPN, svc_a.handler()).spawn();

    let svc_b = PresenceService::start_with_config(ep_b.clone(), Friends::new(vec![key_a]), sink_b, fast_cfg());
    svc_b.add_addr(ep_a.addr());

    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online);
    assert_eq!(svc_b.snapshot().get(&key_a), Some(&Presence::Online));
    assert_eq!(events_b.lock().unwrap().len(), 1);

    // A s'arrête : hors ligne seulement après 2 échecs.
    router_a.shutdown().await.unwrap();
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online);
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Offline);
    assert_eq!(events_b.lock().unwrap().len(), 2);

    svc_a.stop().await;
    svc_b.stop().await;
}

#[tokio::test]
async fn en_jeu_annonce_par_le_pong_et_evenement_au_changement() {
    let (sink_a, _) = collector();
    let (sink_b, events_b) = collector();
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let (ep_b, _) = node(None).await;
    let key_a = *ep_a.id().as_bytes();
    let key_b = *ep_b.id().as_bytes();
    let svc_a = PresenceService::start_with_config(ep_a.clone(), Friends::new(vec![key_b]), sink_a, fast_cfg());
    let router_a = Router::builder(ep_a.clone()).accept(PRESENCE_ALPN, svc_a.handler()).spawn();
    let svc_b = PresenceService::start_with_config(ep_b.clone(), Friends::new(vec![key_a]), sink_b, fast_cfg());
    svc_b.add_addr(ep_a.addr());

    // Sans source : pas en jeu.
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online);
    assert!(!svc_b.in_game(&key_a));

    // Un jeu démarre chez A : B le voit à la sonde suivante, avec un événement (la présence, elle, ne change pas).
    let playing = Arc::new(AtomicBool::new(true));
    let p2 = Arc::clone(&playing);
    svc_a.set_in_game_source(Arc::new(move || p2.load(Ordering::SeqCst)));
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online);
    assert!(svc_b.in_game(&key_a));
    {
        let ev = events_b.lock().unwrap();
        assert_eq!(ev.len(), 2, "en ligne, puis en jeu");
        assert!(!ev[0].in_game && ev[1].in_game && ev[1].presence == Presence::Online);
    }

    // Le jeu se ferme : événement « plus en jeu ».
    playing.store(false, Ordering::SeqCst);
    svc_b.probe_now(key_a).await;
    assert!(!svc_b.in_game(&key_a));
    assert_eq!(events_b.lock().unwrap().len(), 3);

    // Rien de nouveau : pas d'événement de plus.
    svc_b.probe_now(key_a).await;
    assert_eq!(events_b.lock().unwrap().len(), 3);

    router_a.shutdown().await.unwrap();
    svc_a.stop().await;
    svc_b.stop().await;
}

/// Ancien ami (serveur d'avant l'octet d'indicateurs) : `PONG` seul puis fin du flux. Il reste « en ligne », pas « en jeu ».
#[tokio::test]
async fn ancien_serveur_sans_octet_d_indicateurs_reste_en_ligne() {
    #[derive(Debug, Clone)]
    struct OldServer;
    impl ProtocolHandler for OldServer {
        async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
            let served = async {
                let (mut send, mut recv) = conn.accept_bi().await.ok()?;
                let mut buf = [0u8; 4];
                recv.read_exact(&mut buf).await.ok()?;
                send.write_all(PONG).await.ok()?;
                send.finish().ok()?;
                let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
                Some(())
            };
            let _ = served.await;
            Ok(())
        }
    }
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let router_a = Router::builder(ep_a.clone()).accept(PRESENCE_ALPN, OldServer).spawn();
    let (ep_b, _) = node(None).await;
    let key_a = *ep_a.id().as_bytes();
    let (sink, _) = collector();
    let svc_b = PresenceService::start_with_config(ep_b.clone(), Friends::new(vec![key_a]), sink, fast_cfg());
    svc_b.add_addr(ep_a.addr());
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online);
    assert!(!svc_b.in_game(&key_a));
    router_a.shutdown().await.unwrap();
    svc_b.stop().await;
}

/// Ancien client (lit exactement 5 octets) face à un nouveau serveur : il accepte le `PONG` et ignore l'octet en plus.
#[tokio::test]
async fn ancien_client_ignore_l_octet_d_indicateurs() {
    let (sink, _) = collector();
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let (ep_c, _) = node(None).await;
    let key_c = *ep_c.id().as_bytes();
    let svc_a = PresenceService::start_with_config(ep_a.clone(), Friends::new(vec![key_c]), sink, fast_cfg());
    svc_a.set_in_game_source(Arc::new(|| true));
    let router_a = Router::builder(ep_a.clone()).accept(PRESENCE_ALPN, svc_a.handler()).spawn();
    let conn = ep_c.connect(ep_a.addr(), PRESENCE_ALPN).await.unwrap();
    let got = async {
        let (mut s, mut r) = conn.open_bi().await.ok()?;
        s.write_all(PING).await.ok()?;
        s.finish().ok()?;
        let mut buf = [0u8; 5];
        r.read_exact(&mut buf).await.ok()?;
        Some(buf)
    }
    .await;
    assert_eq!(got.as_ref(), Some(PONG));
    conn.close(0u32.into(), b"");
    router_a.shutdown().await.unwrap();
    svc_a.stop().await;
}

#[tokio::test]
async fn iroh_stranger_gets_no_answer() {
    let (sink, _) = collector();
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let (ep_c, _) = node(None).await;
    let key_a = *ep_a.id().as_bytes();
    // A ne connaît personne.
    let svc_a = PresenceService::start_with_config(ep_a.clone(), Friends::new(vec![]), sink.clone(), fast_cfg());
    let router_a = Router::builder(ep_a.clone()).accept(PRESENCE_ALPN, svc_a.handler()).spawn();

    // C se croit ami de A mais A ne l'a pas accepté : aucune réponse.
    let svc_c = PresenceService::start_with_config(ep_c.clone(), Friends::new(vec![key_a]), sink, fast_cfg());
    svc_c.add_addr(ep_a.addr());
    assert_eq!(svc_c.probe_now(key_a).await, Presence::Offline);
    assert_eq!(svc_c.probe_now(key_a).await, Presence::Offline);
    assert_eq!(svc_c.snapshot().get(&key_a), Some(&Presence::Offline));

    // Bas niveau : l'inconnu ne reçoit aucun octet.
    let conn = ep_c.connect(ep_a.addr(), PRESENCE_ALPN).await.unwrap();
    let got = async {
        let (mut s, mut r) = conn.open_bi().await.ok()?;
        s.write_all(PING).await.ok()?;
        let mut buf = [0u8; 5];
        r.read_exact(&mut buf).await.ok()
    }
    .await;
    assert!(got.is_none());

    router_a.shutdown().await.unwrap();
    svc_a.stop().await;
    svc_c.stop().await;
}

/// Retrait réel (#54) : vrai QUIC en boucle locale, vraie base SQLite sur disque. Tant que B est ami de A il reçoit
/// un PONG ; dès que A le retire de sa base, A ne lui répond plus.
#[tokio::test]
async fn ami_retire_ne_recoit_plus_de_pong() {
    use core_lib::types::{Friend, TrustLevel};
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(FriendsDb::open(dir.path().join("friends.db")).unwrap());
    let (sink_a, _) = collector();
    let (sink_b, _) = collector();
    let ep_a = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap();
    let (ep_b, _) = node(None).await;
    let (key_a, key_b) = (*ep_a.id().as_bytes(), *ep_b.id().as_bytes());
    db.add_friend(&Friend { public_key: hex::encode(key_b), name: "B".into(), trust: TrustLevel::Ask, added_at: 1 })
        .unwrap();

    let svc_a = PresenceService::start_with_config(
        ep_a.clone(),
        db.clone(),
        sink_a,
        PresenceConfig { interval: Duration::from_secs(3600), ..fast_cfg() },
    );
    let router_a = Router::builder(ep_a.clone()).accept(PRESENCE_ALPN, svc_a.handler()).spawn();
    let svc_b = PresenceService::start_with_config(ep_b.clone(), Friends::new(vec![key_a]), sink_b, fast_cfg());
    svc_b.add_addr(ep_a.addr());

    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online, "ami : PONG");

    assert!(db.remove_friend(&hex::encode(key_b)).unwrap());
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Online, "un échec isolé ne suffit pas (hystérésis)");
    assert_eq!(svc_b.probe_now(key_a).await, Presence::Offline, "retiré : plus de PONG");

    // Bas niveau : A ferme sans un octet.
    let conn = ep_b.connect(ep_a.addr(), PRESENCE_ALPN).await.unwrap();
    let got = async {
        let (mut s, mut r) = conn.open_bi().await.ok()?;
        s.write_all(PING).await.ok()?;
        let mut buf = [0u8; 5];
        r.read_exact(&mut buf).await.ok()
    }
    .await;
    assert!(got.is_none());

    router_a.shutdown().await.unwrap();
    svc_a.stop().await;
    svc_b.stop().await;
}

#[test]
fn friends_db_adapter() {
    use core_lib::types::{Friend, TrustLevel};
    let db = FriendsDb::open_in_memory().unwrap();
    let k = key(7);
    db.add_friend(&Friend { public_key: hex::encode(k), name: "A".into(), trust: TrustLevel::Ask, added_at: 1 })
        .unwrap();
    let lookup: Arc<dyn FriendLookup> = Arc::new(db);
    assert_eq!(lookup.friend_keys(), vec![k]);
    assert!(lookup.is_friend(&k));
    assert!(!lookup.is_friend(&key(8)));
}
