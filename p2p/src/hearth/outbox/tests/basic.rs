use super::*;

#[tokio::test]
async fn keeps_entry_until_a_member_is_reachable() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path().join("outbox")).unwrap();
    let v = version(g, 1, 1);
    assert!(ob.enqueue(v.clone()).unwrap());
    assert!(!ob.enqueue(v.clone()).unwrap(), "idempotent");
    // Personne de joignable.
    let r = ob.drain(&[]).await;
    assert_eq!((r.delivered.len(), r.pending), (0, 1));
    // Un membre d'un autre groupe ne compte pas.
    let other = Fake::new("autre", ReplicaKind::Member, vec![GroupId([2; 16])], false);
    let r = ob.drain(&[as_dyn(&other)]).await;
    assert_eq!((r.delivered.len(), r.pending, other.calls.load(Ordering::SeqCst)), (0, 1, 0));
    // Un membre qui échoue : l'entrée reste, l'échec est noté (texte nettoyé).
    let bad = Fake::new("bob", ReplicaKind::Member, vec![g], true);
    let r = ob.drain(&[as_dyn(&bad)]).await;
    assert_eq!((r.delivered.len(), r.pending), (0, 1));
    assert_eq!(r.failures.len(), 1);
    assert!(!r.failures[0].2.contains('\n'));
    let e = &ob.pending()[0];
    assert_eq!(e.attempts, 1);
    assert!(e.last_error.is_some());
    // Le membre apparaît.
    let good = Fake::new("carol", ReplicaKind::Member, vec![g], false);
    let r = ob.drain(&[as_dyn(&bad), as_dyn(&good)]).await;
    assert_eq!(r.delivered, vec![v.id()]);
    assert!(ob.is_empty());
    assert!(!tmp.path().join("outbox").join(format!("{}.json", v.id())).exists());
}

#[tokio::test]
async fn guardian_does_not_release_and_is_not_repeated() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let dir = tmp.path().join("outbox");
    let ob = Outbox::open(&dir).unwrap();
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let guard = Fake::new("gardien-1", ReplicaKind::Guardian, vec![g], false);
    let r = ob.drain(&[as_dyn(&guard)]).await;
    assert_eq!((r.delivered.len(), r.pending), (0, 1));
    let r = ob.drain(&[as_dyn(&guard)]).await;
    assert_eq!(r.pending, 1);
    assert_eq!(guard.calls.load(Ordering::SeqCst), 1, "le gardien ne reçoit pas deux fois la même entrée");
    // Après un redémarrage, la mémoire des gardiens servis est conservée.
    drop(ob);
    let ob = Outbox::open(&dir).unwrap();
    assert_eq!(ob.pending()[0].delivered.len(), 1);
    ob.drain(&[as_dyn(&guard)]).await;
    assert_eq!(guard.calls.load(Ordering::SeqCst), 1);
    // Le membre libère l'entrée.
    let m = Fake::new("dave", ReplicaKind::Member, vec![g], false);
    let r = ob.drain(&[as_dyn(&guard), as_dyn(&m)]).await;
    assert_eq!(r.delivered.len(), 1);
    assert!(ob.is_empty());
}

#[tokio::test]
async fn survives_restart_and_skips_bad_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("outbox");
    let g = GroupId([1; 16]);
    {
        let ob = Outbox::open(&dir).unwrap();
        ob.enqueue(version(g, 1, 1)).unwrap();
        ob.enqueue(version(g, 2, 2)).unwrap();
    }
    fs::write(dir.join(format!("{}.json", "f".repeat(64))), b"{pas du json").unwrap();
    fs::write(dir.join(".reste.json.tmp-1"), b"x").unwrap();
    fs::write(dir.join("autre.txt"), b"x").unwrap();
    let ob = Outbox::open(&dir).unwrap();
    assert_eq!(ob.len(), 2);
    assert_eq!(ob.skipped().len(), 1);
    assert!(!dir.join(".reste.json.tmp-1").exists());
    assert_eq!(ob.pinned_collections().len(), 2);
    assert!(ob.remove(&ob.pending()[0].id()).unwrap());
    assert_eq!(Outbox::open(&dir).unwrap().len(), 1);
}

#[tokio::test]
async fn rejects_unsigned_versions_and_overflow() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    let mut v = version(g, 1, 1);
    v.header.played_secs += 1;
    assert!(matches!(ob.enqueue(v), Err(OutboxError::Invalid(_))));
    assert!(ob.is_empty());
}

#[tokio::test]
async fn concurrent_drain_is_refused() {
    struct Slow(tokio::sync::Notify, GroupId);
    impl Replica for Slow {
        fn id(&self) -> String {
            "lent".into()
        }
        fn kind(&self) -> ReplicaKind {
            ReplicaKind::Member
        }
        fn serves(&self, g: &GroupId) -> bool {
            *g == self.1
        }
        fn push<'a>(&'a self, _e: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
            Box::pin(async move {
                self.0.notified().await;
                Ok(())
            })
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Arc::new(Outbox::open(tmp.path()).unwrap());
    ob.enqueue(version(g, 1, 1)).unwrap();
    let slow = Arc::new(Slow(tokio::sync::Notify::new(), g));
    let (ob2, slow2) = (ob.clone(), slow.clone());
    let first = tokio::spawn(async move { ob2.drain(&[slow2 as Arc<dyn Replica>]).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = ob.drain(&[]).await;
    assert!(second.busy);
    slow.0.notify_one();
    let r = first.await.unwrap();
    assert_eq!(r.delivered.len(), 1);
}

#[tokio::test]
async fn drain_loop_delivers_when_member_appears_and_stops() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Arc::new(Outbox::open(tmp.path()).unwrap());
    let online = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let member = Fake::new("erin", ReplicaKind::Member, vec![g], false);
    let (o2, m2) = (online.clone(), member.clone());
    let task = ob.spawn_drain_loop(
        Arc::new(move || if o2.load(Ordering::SeqCst) { vec![m2.clone() as Arc<dyn Replica>] } else { vec![] }),
        Duration::from_millis(100),
    );
    ob.enqueue(version(g, 1, 1)).unwrap();
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(ob.len(), 1, "personne en ligne : l'entrée attend");
    online.store(true, Ordering::SeqCst);
    ob.wake();
    for _ in 0..50 {
        if ob.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ob.is_empty());
    task.stop().await;
}
