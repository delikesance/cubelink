use super::super::model::{testutil, HearthSigner};
use super::super::version::{VersionHeader, VersionKind};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn version(group: GroupId, number: u64, tag: u8) -> SignedVersion {
    let k = testutil::key(1);
    let header = VersionHeader {
        group_id: group,
        number,
        parent: if number == 1 { None } else { Some(VersionId([tag; 32])) },
        epoch: 0,
        author: k.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 100 + number,
        played_secs: 5,
        kind: VersionKind::Checkpoint,
        collection: [tag; 32],
        total_size: 9,
    };
    SignedVersion::sign(&k, header).unwrap()
}

struct Fake {
    id: &'static str,
    kind: ReplicaKind,
    groups: Vec<GroupId>,
    fail: bool,
    calls: AtomicUsize,
}

impl Fake {
    fn new(id: &'static str, kind: ReplicaKind, groups: Vec<GroupId>, fail: bool) -> Arc<Self> {
        Arc::new(Self { id, kind, groups, fail, calls: AtomicUsize::new(0) })
    }
}

impl Replica for Fake {
    fn id(&self) -> String {
        self.id.into()
    }
    fn kind(&self) -> ReplicaKind {
        self.kind
    }
    fn serves(&self, g: &GroupId) -> bool {
        self.groups.contains(g)
    }
    fn push<'a>(&'a self, _e: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err(PushError::new("hors ligne\nbizarre"))
            } else {
                Ok(())
            }
        })
    }
}

fn as_dyn(r: &Arc<Fake>) -> Arc<dyn Replica> {
    r.clone()
}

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

// --- #99 : quorum, cibles indépendantes, refus, regroupement -------------------------------------------

/// Une version d'une chaîne réelle (le parent est l'identifiant du parent donné).
fn chain(group: GroupId, number: u64, parent: Option<&SignedVersion>, kind: VersionKind) -> SignedVersion {
    let k = testutil::key(1);
    let header = VersionHeader {
        group_id: group,
        number,
        parent: parent.map(SignedVersion::id),
        epoch: 0,
        author: k.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 100 + number,
        played_secs: 5,
        kind,
        collection: [number as u8; 32],
        total_size: 9,
    };
    SignedVersion::sign(&k, header).unwrap()
}

#[derive(Clone, Copy)]
enum Behavior {
    Ok,
    Fail,
    Refuse,
    /// Ne rend jamais la main (membre en panne ou très lent).
    Hang,
}

struct Scripted {
    id: &'static str,
    group: GroupId,
    behavior: Mutex<Behavior>,
    calls: AtomicUsize,
}

impl Scripted {
    fn new(id: &'static str, group: GroupId, behavior: Behavior) -> Arc<Self> {
        Arc::new(Self { id, group, behavior: Mutex::new(behavior), calls: AtomicUsize::new(0) })
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    fn dynr(self: &Arc<Self>) -> Arc<dyn Replica> {
        self.clone()
    }
}

impl Replica for Scripted {
    fn id(&self) -> String {
        self.id.into()
    }
    fn kind(&self) -> ReplicaKind {
        ReplicaKind::Member
    }
    fn serves(&self, g: &GroupId) -> bool {
        *g == self.group
    }
    fn push<'a>(&'a self, _e: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let b = *lock(&self.behavior);
            match b {
                Behavior::Ok => Ok(()),
                Behavior::Fail => Err(PushError::new("hors ligne")),
                Behavior::Refuse => Err(PushError::refused("oversize")),
                Behavior::Hang => std::future::pending().await,
            }
        })
    }
}

/// Un passage qui ne doit pas attendre le membre lent : sinon le test échoue au lieu de bloquer.
async fn quick(ob: &Outbox, reachable: &[Arc<dyn Replica>]) -> DrainReport {
    tokio::time::timeout(Duration::from_secs(5), ob.drain(reachable)).await.expect("le passage attend un membre lent")
}

#[tokio::test]
async fn needs_two_acks_with_three_members_and_does_not_wait_for_the_slow_one() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 2));
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let (a, b, slow) = (
        Scripted::new("a", g, Behavior::Ok),
        Scripted::new("b", g, Behavior::Ok),
        Scripted::new("lent", g, Behavior::Hang),
    );
    let r = quick(&ob, &[slow.dynr(), a.dynr(), b.dynr()]).await;
    assert_eq!(r.delivered, vec![v.id()]);
    assert!(ob.is_empty());
    assert!(!tmp.path().join(format!("{}.json", v.id())).exists());
}

#[tokio::test]
async fn an_ack_from_a_member_who_left_does_not_count() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 2));
    let left = Arc::new(Mutex::new(false));
    let l = left.clone();
    ob.set_members(Arc::new(move |_, k| !(k == "b" && *lock(&l))));
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let (a, b) = (Scripted::new("a", g, Behavior::Fail), Scripted::new("b", g, Behavior::Ok));
    let r = quick(&ob, &[a.dynr(), b.dynr()]).await;
    assert_eq!(r.delivered.len(), 0, "un seul accusé ne suffit pas");
    // `b` quitte le groupe (il reste 2 autres membres : `a` et un nouveau) : son accusé ne compte plus.
    *lock(&left) = true;
    let r = quick(&ob, &[a.dynr()]).await;
    assert_eq!((r.delivered.len(), r.pending), (0, 1), "l'accusé du membre parti ne suffit pas");
    *lock(&a.behavior) = Behavior::Ok;
    let r = quick(&ob, &[a.dynr()]).await;
    assert_eq!(r.delivered.len(), 0, "a seul : encore un accusé de moins que le quorum");
}

#[tokio::test]
async fn one_ack_is_kept_on_disk_until_a_second_member_confirms() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 2));
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let (a, b) = (Scripted::new("a", g, Behavior::Ok), Scripted::new("b", g, Behavior::Fail));
    let r = quick(&ob, &[a.dynr(), b.dynr()]).await;
    assert_eq!((r.delivered.len(), r.pending), (0, 1), "un seul accusé ne suffit pas");
    assert_eq!(ob.pending()[0].stored, BTreeSet::from(["a".to_string()]));
    // Redémarrage : l'accusé est conservé, et `a` n'est pas redérangé.
    drop(ob);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 2));
    assert_eq!(ob.pending()[0].stored.len(), 1);
    *lock(&b.behavior) = Behavior::Ok;
    let r = quick(&ob, &[a.dynr(), b.dynr()]).await;
    assert_eq!(r.delivered, vec![v.id()]);
    assert_eq!(a.calls(), 1, "un membre déjà accusé n'est pas renvoyé");
}

#[tokio::test]
async fn a_group_of_two_needs_a_single_ack() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 1));
    ob.enqueue(version(g, 1, 1)).unwrap();
    let a = Scripted::new("a", g, Behavior::Ok);
    assert_eq!(quick(&ob, &[a.dynr()]).await.delivered.len(), 1);
}

#[tokio::test]
async fn a_slow_target_does_not_hold_back_another_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let (g1, g2) = (GroupId([1; 16]), GroupId([2; 16]));
    let ob = Arc::new(Outbox::open(tmp.path()).unwrap());
    let (v1, v2) = (version(g1, 1, 1), version(g2, 1, 2));
    ob.enqueue(v1.clone()).unwrap();
    ob.enqueue(v2.clone()).unwrap();
    let reach = vec![Scripted::new("lent", g1, Behavior::Hang).dynr(), Scripted::new("vif", g2, Behavior::Ok).dynr()];
    let ob2 = ob.clone();
    let pass = tokio::spawn(async move { ob2.drain(&reach).await });
    for _ in 0..100 {
        if !ob.contains(&v2.id()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!ob.contains(&v2.id()), "l'entrée du groupe rapide part sans attendre le membre lent de l'autre");
    assert!(ob.contains(&v1.id()));
    pass.abort();
}

#[tokio::test]
async fn explicit_refusal_stops_retries_and_marks_the_entry_failed_but_pinned() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 1));
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let refuser = Scripted::new("bob", g, Behavior::Refuse);
    let r = quick(&ob, &[refuser.dynr()]).await;
    assert_eq!((r.delivered.len(), r.pending, r.failures.len()), (0, 1, 1));
    let e = &ob.pending()[0];
    assert_eq!(e.failed.as_deref(), Some("oversize"));
    assert_eq!(e.refused.get("bob").map(String::as_str), Some("oversize"));
    assert_eq!(e.attempts, 1, "le refus compte une tentative : le départ ne l'attend pas");
    assert_eq!(ob.pinned_collections(), vec![(g, v.header.collection)], "la version reste épinglée");
    // Plus aucune tentative, ni au passage suivant ni après redémarrage.
    quick(&ob, &[refuser.dynr()]).await;
    drop(ob);
    let ob = Outbox::open(tmp.path()).unwrap();
    quick(&ob, &[refuser.dynr()]).await;
    assert_eq!(refuser.calls(), 1);
    assert_eq!(ob.len(), 1);
    // Au démarrage de l'application, les refus sont rejoués (le membre a pu confirmer entre-temps).
    ob.retry_failed();
    *lock(&refuser.behavior) = Behavior::Ok;
    assert_eq!(quick(&ob, &[refuser.dynr()]).await.delivered, vec![v.id()]);
}

#[tokio::test]
async fn one_refusal_does_not_fail_the_entry_while_the_quorum_is_reachable() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 3)); // quorum 2 parmi 3 autres
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let (a, b, c) = (
        Scripted::new("a", g, Behavior::Refuse),
        Scripted::new("b", g, Behavior::Ok),
        Scripted::new("c", g, Behavior::Fail),
    );
    quick(&ob, &[a.dynr(), b.dynr(), c.dynr()]).await;
    assert!(ob.pending()[0].failed.is_none());
    *lock(&c.behavior) = Behavior::Ok;
    let r = quick(&ob, &[a.dynr(), b.dynr(), c.dynr()]).await;
    assert_eq!(r.delivered, vec![v.id()]);
    assert_eq!(a.calls(), 1, "le refus n'est pas retenté");
}

#[tokio::test]
async fn two_refusals_out_of_two_others_make_the_quorum_impossible() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    ob.set_others(Arc::new(|_| 2));
    ob.enqueue(version(g, 1, 1)).unwrap();
    let (a, b) = (Scripted::new("a", g, Behavior::Ok), Scripted::new("b", g, Behavior::Refuse));
    quick(&ob, &[a.dynr(), b.dynr()]).await;
    assert!(ob.pending()[0].failed.is_some(), "un accusé et un refus : le quorum de 2 n'arrivera pas");
}

#[tokio::test]
async fn a_new_checkpoint_replaces_the_queued_checkpoints_of_its_lineage() {
    let tmp = tempfile::tempdir().unwrap();
    let (g, other) = (GroupId([1; 16]), GroupId([2; 16]));
    let ob = Outbox::open(tmp.path()).unwrap();
    let c1 = chain(g, 1, None, VersionKind::Checkpoint);
    let c2 = chain(g, 2, Some(&c1), VersionKind::Checkpoint);
    let c3 = chain(g, 3, Some(&c2), VersionKind::Checkpoint);
    let alien = chain(other, 1, None, VersionKind::Checkpoint);
    ob.enqueue(alien.clone()).unwrap();
    ob.enqueue(c1.clone()).unwrap();
    ob.enqueue(c2.clone()).unwrap();
    assert!(!ob.contains(&c1.id()) && ob.contains(&c2.id()));
    assert!(
        !tmp.path().join(format!("{}.json", c1.id())).exists(),
        "le fichier de l'ancien point de reprise est supprimé"
    );
    ob.enqueue(c3.clone()).unwrap();
    assert_eq!(ob.len(), 2);
    assert!(ob.contains(&c3.id()) && ob.contains(&alien.id()));
    assert_eq!(ob.pinned_collections().len(), 2, "la collection retirée n'est plus épinglée");
}

#[tokio::test]
async fn sessions_and_restores_are_never_grouped() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Outbox::open(tmp.path()).unwrap();
    let c1 = chain(g, 1, None, VersionKind::Checkpoint);
    let s2 = chain(g, 2, Some(&c1), VersionKind::Session);
    let c3 = chain(g, 3, Some(&s2), VersionKind::Checkpoint);
    let r4 = chain(g, 4, Some(&c3), VersionKind::Restore { from: c1.id() });
    let c5 = chain(g, 5, Some(&r4), VersionKind::Checkpoint);
    for v in [&c1, &s2, &c3, &r4, &c5] {
        ob.enqueue(v.clone()).unwrap();
    }
    // Chaque Checkpoint s'arrête au premier Session/Restore de sa lignée : seuls les ancêtres directs partent.
    assert!(ob.contains(&c1.id()) && ob.contains(&s2.id()) && ob.contains(&r4.id()) && ob.contains(&c5.id()));
    assert!(ob.contains(&c3.id()), "c3 est parent d'un Restore, pas d'un Checkpoint");
    assert_eq!(ob.len(), 5);
}

#[tokio::test]
async fn an_entry_removed_during_a_pass_is_not_recreated_on_disk() {
    struct Remover(Arc<Outbox>);
    impl Replica for Remover {
        fn id(&self) -> String {
            "a".into()
        }
        fn kind(&self) -> ReplicaKind {
            ReplicaKind::Member
        }
        fn serves(&self, _: &GroupId) -> bool {
            true
        }
        fn push<'a>(&'a self, e: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
            Box::pin(async move {
                self.0.remove(&e.id()).unwrap(); // regroupée ou groupe oublié pendant la remise
                Ok(())
            })
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let ob = Arc::new(Outbox::open(tmp.path()).unwrap());
    ob.set_others(Arc::new(|_| 2)); // un accusé ne suffit pas : l'entrée serait réécrite
    let v = version(g, 1, 1);
    ob.enqueue(v.clone()).unwrap();
    let r = quick(&ob, &[Arc::new(Remover(ob.clone())) as Arc<dyn Replica>]).await;
    assert!(r.delivered.is_empty() && ob.is_empty());
    assert!(!tmp.path().join(format!("{}.json", v.id())).exists());
}

#[tokio::test]
async fn entries_written_before_the_quorum_fields_still_load() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GroupId([1; 16]);
    let v = version(g, 1, 1);
    let old = serde_json::json!({ "version": v, "queued_at": 5, "delivered": [], "attempts": 2, "last_error": "x" });
    fs::write(tmp.path().join(format!("{}.json", v.id())), serde_json::to_vec(&old).unwrap()).unwrap();
    let ob = Outbox::open(tmp.path()).unwrap();
    assert!(ob.skipped().is_empty());
    let e = &ob.pending()[0];
    assert!(e.stored.is_empty() && e.refused.is_empty() && e.failed.is_none());
    assert_eq!(e.attempts, 2);
}
