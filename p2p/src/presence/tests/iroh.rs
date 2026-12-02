//! Présence sur le vrai transport iroh : ping/pong, indicateur de jeu, inconnus et compatibilité.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use core_lib::types::Presence;
use iroh::endpoint::{presets, Connection};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, RelayMode};

use super::support::{collector, fast_cfg, key, Friends};
use crate::friends_db::FriendsDb;
use crate::presence::{FriendLookup, PresenceConfig, PresenceHandler, PresenceService, PING, PONG, PRESENCE_ALPN};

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
