use super::*;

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
