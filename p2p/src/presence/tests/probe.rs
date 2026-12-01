//! Sonde sur ping simulé : événements, délais, bornes de concurrence et arrêt.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::types::Presence;

use super::support::{collector, fake, fast_cfg, key, Friends};
use crate::presence::{PeerKey, PingFn, PresenceConfig};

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
