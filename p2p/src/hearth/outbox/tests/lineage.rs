use super::*;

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
