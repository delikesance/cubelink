use super::*;

use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::RelayMode;
use std::sync::atomic::{AtomicBool, Ordering};

struct Friends(Vec<PeerKey>);
impl FriendLookup for Friends {
    fn friend_keys(&self) -> Vec<PeerKey> {
        self.0.clone()
    }
    fn is_friend(&self, key: &PeerKey) -> bool {
        self.0.contains(key)
    }
}

#[derive(Default)]
struct Policy {
    sharing: AtomicBool,
    granted: Mutex<Vec<PeerKey>>,
}
impl JoinPolicy for Policy {
    fn is_sharing(&self) -> bool {
        self.sharing.load(Ordering::SeqCst)
    }
    fn is_allowed(&self, key: &PeerKey) -> bool {
        self.granted.lock().unwrap().contains(key)
    }
    fn grant(&self, key: &PeerKey) {
        self.granted.lock().unwrap().push(*key);
    }
}

type Events = Arc<Mutex<Vec<JoinRequestEvent>>>;

async fn ep() -> Endpoint {
    Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap()
}

struct Rig {
    host: Endpoint,
    router: Router,
    handler: JoinRequestHandler,
    policy: Arc<Policy>,
    events: Events,
}

async fn rig(friends: Vec<PeerKey>, sharing: bool, window: Duration, cooldown: Duration) -> Rig {
    let host = ep().await;
    let policy = Arc::new(Policy::default());
    policy.sharing.store(sharing, Ordering::SeqCst);
    let events: Events = Arc::default();
    let e2 = Arc::clone(&events);
    let sink: JoinRequestSink = Arc::new(move |e| e2.lock().unwrap().push(e));
    let handler = JoinRequestHandler::with_timing(Arc::new(Friends(friends)), policy.clone(), sink, window, cooldown);
    let router = Router::builder(host.clone()).accept(JOIN_REQUEST_ALPN, handler.clone()).spawn();
    Rig { host, router, handler, policy, events }
}

async fn wait_pending(h: &JoinRequestHandler, n: usize) {
    for _ in 0..100 {
        if h.pending().len() == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("demandes en attente : {} au lieu de {n}", h.pending().len());
}

#[tokio::test]
async fn acceptee_accorde_l_acces_avant_la_reponse() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    let addr = r.host.addr();
    let g2 = guest.clone();
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    assert_eq!(r.handler.pending(), vec![gk]);
    assert!(r.handler.answer(&gk, Decision::Accept));
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Accepted);
    assert_eq!(*r.policy.granted.lock().unwrap(), vec![gk]);
    let ev = r.events.lock().unwrap().clone();
    assert_eq!(ev, vec![JoinRequestEvent::Received(gk), JoinRequestEvent::Ended(gk)]);
    // Déjà accepté : une nouvelle demande est acceptée sans déranger l'hôte.
    assert_eq!(send_join_request(&guest, r.host.addr()).await.unwrap(), JoinAnswer::Accepted);
    assert_eq!(r.events.lock().unwrap().len(), 2);
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn refusee_puis_limitee() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_secs(10), Duration::from_secs(60)).await;
    let addr = r.host.addr();
    let g2 = guest.clone();
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    assert!(r.handler.answer(&gk, Decision::Refuse));
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Refused);
    assert!(r.policy.granted.lock().unwrap().is_empty());
    // Redemande trop tôt : refus immédiat, aucun nouvel événement.
    assert_eq!(send_join_request(&guest, r.host.addr()).await.unwrap(), JoinAnswer::Refused);
    assert_eq!(r.events.lock().unwrap().len(), 2);
    assert!(r.handler.pending().is_empty());
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn redemande_possible_apres_le_delai() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_secs(10), Duration::from_millis(300)).await;
    let (g2, addr) = (guest.clone(), r.host.addr());
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    assert!(r.handler.answer(&gk, Decision::Refuse));
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Refused);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let (g2, addr) = (guest.clone(), r.host.addr());
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    assert!(r.handler.answer(&gk, Decision::Accept));
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Accepted);
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn non_ami_ferme_sans_reponse_et_sans_evenement() {
    let stranger = ep().await;
    let r = rig(vec![], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    let err = send_join_request(&stranger, r.host.addr()).await.unwrap_err();
    assert!(err.contains("ami"), "{err}");
    assert!(r.events.lock().unwrap().is_empty());
    assert!(r.handler.pending().is_empty());
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn rien_de_partage_refus_immediat() {
    let guest = ep().await;
    let r = rig(vec![*guest.id().as_bytes()], false, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    assert_eq!(send_join_request(&guest, r.host.addr()).await.unwrap(), JoinAnswer::Refused);
    assert!(r.events.lock().unwrap().is_empty());
    assert!(r.policy.granted.lock().unwrap().is_empty());
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn expire_apres_la_fenetre_sans_penalite() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_millis(300), REFUSE_COOLDOWN).await;
    assert_eq!(send_join_request(&guest, r.host.addr()).await.unwrap(), JoinAnswer::Expired);
    assert!(r.handler.pending().is_empty());
    assert_eq!(r.events.lock().unwrap().last(), Some(&JoinRequestEvent::Ended(gk)));
    // Pas de pénalité : le demandeur peut redemander et l'hôte voit la demande.
    let (g2, addr) = (guest.clone(), r.host.addr());
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    assert!(r.handler.answer(&gk, Decision::Accept));
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Accepted);
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn une_seule_demande_en_attente_par_pair() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    let (g2, addr) = (guest.clone(), r.host.addr());
    let first = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    let second = send_join_request(&guest, r.host.addr()).await;
    assert!(second.is_err(), "deuxième demande en attente refusée : {second:?}");
    assert_eq!(r.handler.pending().len(), 1, "la première reste en attente");
    assert!(r.handler.answer(&gk, Decision::Accept));
    assert_eq!(first.await.unwrap().unwrap(), JoinAnswer::Accepted);
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn demandeur_parti_retire_la_demande() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    let (g2, addr) = (guest.clone(), r.host.addr());
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    task.abort();
    let _ = task.await;
    wait_pending(&r.handler, 0).await;
    for _ in 0..50 {
        if r.events.lock().unwrap().last() == Some(&JoinRequestEvent::Ended(gk)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(r.events.lock().unwrap().last(), Some(&JoinRequestEvent::Ended(gk)));
    assert!(!r.handler.answer(&gk, Decision::Accept), "plus rien à décider");
    assert!(r.policy.granted.lock().unwrap().is_empty());
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn partage_arrete_annule_les_demandes_et_accepter_sans_partage_ne_donne_rien() {
    let guest = ep().await;
    let gk = *guest.id().as_bytes();
    let r = rig(vec![gk], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    let (g2, addr) = (guest.clone(), r.host.addr());
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    r.handler.cancel_all();
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Expired);
    // Le partage s'arrête pendant l'attente : accepter ne donne aucun accès.
    let (g2, addr) = (guest.clone(), r.host.addr());
    let task = tokio::spawn(async move { send_join_request(&g2, addr).await });
    wait_pending(&r.handler, 1).await;
    r.policy.sharing.store(false, Ordering::SeqCst);
    assert!(!r.handler.answer(&gk, Decision::Accept));
    assert_eq!(task.await.unwrap().unwrap(), JoinAnswer::Expired);
    assert!(r.policy.granted.lock().unwrap().is_empty());
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn message_invalide_ferme_sans_reponse() {
    let guest = ep().await;
    let r = rig(vec![*guest.id().as_bytes()], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    for payload in [vec![9u8], vec![REQUEST, REQUEST], vec![0u8; MAX_REQUEST_BYTES + 50], vec![]] {
        let conn = guest.connect(r.host.addr(), JOIN_REQUEST_ALPN).await.unwrap();
        let (mut s, mut rv) = conn.open_bi().await.unwrap();
        let _ = s.write_all(&payload).await;
        let _ = s.finish();
        let mut b = [0u8; 1];
        assert!(rv.read_exact(&mut b).await.is_err(), "aucun octet pour un message refusé");
        conn.close(0u32.into(), b"");
    }
    assert!(r.events.lock().unwrap().is_empty());
    assert!(r.handler.pending().is_empty());
    r.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn trop_de_demandes_en_attente_refusees() {
    let r = rig(vec![], true, Duration::from_secs(10), REFUSE_COOLDOWN).await;
    // Remplit le carnet directement (une clé par ami fictif) : la 33e demande est fermée.
    let mut friends = Vec::new();
    for i in 0..=MAX_PENDING {
        let mut k = [0u8; 32];
        k[0] = i as u8 + 1;
        friends.push(k);
    }
    for k in friends.iter().take(MAX_PENDING) {
        assert!(matches!(r.handler.admit(*k), Admission::Wait(..)));
    }
    assert!(matches!(r.handler.admit(friends[MAX_PENDING]), Admission::Reject));
    r.handler.cancel_all();
    assert!(r.handler.pending().is_empty());
    r.router.shutdown().await.unwrap();
    let _ = &r.host;
}
