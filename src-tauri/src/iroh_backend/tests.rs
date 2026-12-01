use super::addr::{addr_of_ips, to_peer_addr};
use super::*;
use core_lib::types::{Error, Result as CoreResult};
use iroh::SecretKey;
use p2p_lib::friends_db::PeerAddr;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;

const MS: fn(u64) -> Duration = Duration::from_millis;

#[tokio::test]
async fn transfert_fige_passe_en_echec_francais() {
    let act = Activity::new();
    act.touch();
    let cancelled = AtomicBool::new(false);
    // Futur qui ne finit jamais (hôte muet) et ignore même l'annulation : la grâce prend le relais.
    let r: CoreResult<()> = run_with_watchdog(
        std::future::pending(),
        &act,
        || false,
        || cancelled.store(true, Ordering::SeqCst),
        MS(120),
        MS(20),
        MS(100),
    )
    .await;
    assert!(cancelled.load(Ordering::SeqCst), "annulation demandée");
    let msg = match r {
        Err(Error::Other(m)) => m,
        other => panic!("{other:?}"),
    };
    assert!(msg.contains("figé") && msg.contains("réessayez"), "{msg}");
}

#[tokio::test]
async fn annulation_d_inactivite_remplace_l_erreur_annule() {
    let act = Activity::new();
    let flag = Arc::new(AtomicBool::new(false));
    let f2 = flag.clone();
    let fut = async move {
        while !f2.load(Ordering::SeqCst) {
            tokio::time::sleep(MS(5)).await;
        }
        Err::<(), _>(Error::Cancelled)
    };
    let r =
        run_with_watchdog(fut, &act, || false, || flag.store(true, Ordering::SeqCst), MS(60), MS(10), MS(500)).await;
    assert!(matches!(r, Err(Error::Other(ref m)) if m.contains("figé")), "{r:?}");
}

#[tokio::test]
async fn pas_d_echec_si_actif_en_pause_ou_termine() {
    // Terminé avant le délai : résultat inchangé.
    let act = Activity::new();
    let r = run_with_watchdog(async { Ok::<_, Error>(7) }, &act, || false, || {}, MS(50), MS(10), MS(50)).await;
    assert_eq!(r.unwrap(), 7);
    // En pause plus longtemps que le délai : aucun échec.
    let act = Activity::new();
    let fut = async {
        tokio::time::sleep(MS(200)).await;
        Ok::<_, Error>(1)
    };
    let r = run_with_watchdog(fut, &act, || true, || panic!("pas d'annulation en pause"), MS(60), MS(10), MS(50)).await;
    assert_eq!(r.unwrap(), 1);
    // Activité régulière : pas d'échec.
    let act = Arc::new(Activity::new());
    let a2 = act.clone();
    let fut = async move {
        for _ in 0..10 {
            tokio::time::sleep(MS(20)).await;
            a2.touch();
        }
        Ok::<_, Error>(2)
    };
    let r = run_with_watchdog(fut, &act, || false, || panic!("actif"), MS(100), MS(10), MS(50)).await;
    assert_eq!(r.unwrap(), 2);
}

#[test]
fn fusion_d_adresses_observees() {
    let id = SecretKey::from_bytes(&[9u8; 32]).public();
    let ip = |n: u16| -> SocketAddr { format!("10.0.0.{n}:{n}").parse().unwrap() };
    // Une observation ne remplace pas les IP connues : union, la plus récente en tête.
    assert_eq!(merge_ips(&[ip(1), ip(2)], &[ip(3)]), vec![ip(3), ip(1), ip(2)]);
    // Observation sans IP : IP conservées. Sans ancien : tel quel. Doublons écartés, l'observée remonte en tête.
    assert_eq!(merge_ips(&[ip(1), ip(2)], &[]), vec![ip(1), ip(2)]);
    assert_eq!(merge_ips(&[], &[ip(1)]), vec![ip(1)]);
    assert_eq!(merge_ips(&[ip(1), ip(2)], &[ip(2)]), vec![ip(2), ip(1)]);
    // Borne : les plus anciennes sortent en premier.
    let many: Vec<SocketAddr> = (1..=8).map(ip).collect();
    let m = merge_ips(&many, &[ip(9)]);
    assert_eq!(m.len(), p2p_lib::friends_db::MAX_PEER_ADDRS);
    assert_eq!(m[0], ip(9));
    assert!(!m.contains(&ip(8)), "la plus ancienne est sortie");
    // Aucun relais dans l'adresse reconstruite, même si l'observation en portait un (#55).
    let relay: iroh::RelayUrl = "https://relay.example./".parse().unwrap();
    let observed = addr_of_ips(id, &[ip(1)]).with_relay_url(relay);
    assert_eq!(
        addr_of_ips(observed.id, &merge_ips(&[], &observed.ip_addrs().copied().collect::<Vec<_>>()))
            .relay_urls()
            .count(),
        0
    );
    // Aller-retour base : l'ordre de récence et les IP sont restitués, jamais le relais (aucun relais contacté, même
    // un ancien relais n0 mémorisé) ; valeurs illisibles ignorées.
    let key = hex::encode(id.as_bytes());
    let ordered = [ip(3), ip(1), ip(2)];
    let stored = to_peer_addr(&ordered);
    assert!(stored.relay.is_none(), "plus de relais écrit en base");
    assert_eq!(stored.addrs, ["10.0.0.3:3", "10.0.0.1:1", "10.0.0.2:2"], "ordre de récence conservé");
    assert_eq!(addr_from_stored(&key, &stored).unwrap(), addr_of_ips(id, &ordered));
    let legacy = PeerAddr { relay: Some("https://euc1-1.relay.n0.iroh.link./".into()), addrs: vec![ip(1).to_string()] };
    assert_eq!(
        addr_from_stored(&key, &legacy).unwrap().relay_urls().count(),
        0,
        "relais mémorisé par une ancienne version ignoré"
    );
    let junk = PeerAddr { relay: Some("pas une url".into()), addrs: vec!["x".into()] };
    assert_eq!(addr_from_stored(&key, &junk).unwrap(), EndpointAddr::new(id));
    assert!(addr_from_stored("zz", &junk).is_none());
}

#[test]
fn adresses_publiques_detectees() {
    let a = |s: &str| s.parse::<SocketAddr>().unwrap();
    assert_eq!(public_addr_flags(&[a("[2a01:e0a:1:2::3]:4000")]), (true, false));
    assert_eq!(public_addr_flags(&[a("192.168.1.2:1"), a("[2001:db8::1]:1")]), (true, false));
    // IPv4 publique directe, sans NAT : joignable aussi.
    assert_eq!(public_addr_flags(&[a("93.184.216.34:1"), a("192.168.1.2:1")]), (false, true));
    for local in [
        "[::1]:1",
        "[fe80::1]:1",
        "[fd12:3456::1]:1",
        "[ff02::1]:1",
        "192.168.1.2:1",
        "100.64.1.2:1",
        "169.254.1.2:1",
        "127.0.0.1:1",
    ] {
        assert_eq!(public_addr_flags(&[a(local)]), (false, false), "{local}");
    }
    assert_eq!(public_addr_flags(&[]), (false, false));
}

#[test]
fn delais_par_defaut_coherents() {
    assert!(DEFAULT_STALL_RETRY < DEFAULT_INACTIVITY);
    assert!(inactivity_message(Duration::from_secs(60)).contains("60 s"));
    let o = IrohOptions::default();
    assert_eq!((o.inactivity, o.stall_retry), (DEFAULT_INACTIVITY, DEFAULT_STALL_RETRY));
}
