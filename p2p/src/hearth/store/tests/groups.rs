use super::*;

#[test]
fn create_reopen_and_revalidate() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path().join("hearth")).unwrap();
    let (a, b) = (testutil::key(1), testutil::key(2));
    let op = create_op(&a, &[b.peer_key()]);
    let key = GroupKey::random();
    let g = store.create(&op, key.clone()).unwrap();
    let id = g.id();
    assert_eq!(store.list().unwrap(), vec![id]);
    assert!(matches!(store.create(&op, key.clone()), Err(StoreError::AlreadyExists)));

    let again = store.open_group(&id).unwrap();
    assert_eq!(again.state(), g.state());
    assert_eq!(again.key(), &key);
    assert_eq!(again.ops().len(), 1);

    // La clé n'apparaît jamais dans les journaux.
    assert_eq!(format!("{:?}", again.key()), "GroupKey(..)");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(g.dir().join("group.key")).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "group.key ne doit être lisible que par son propriétaire");
    }
}

#[test]
fn corrupt_chain_is_refused_not_half_loaded() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let a = testutil::key(1);
    let g = store.create(&create_op(&a, &[]), GroupKey::random()).unwrap();
    let id = g.id();
    // Une signature altérée invalide toute la chaîne.
    let path = g.dir().join("ops.jsonl");
    let text = fs::read_to_string(&path).unwrap();
    let tampered = text.replace("Les copains", "Les copaine");
    fs::write(&path, tampered).unwrap();
    assert!(matches!(store.open_group(&id), Err(StoreError::Corrupt(_))));
    // Fichier tronqué.
    fs::write(&path, &text.as_bytes()[..text.len() / 2]).unwrap();
    assert!(matches!(store.open_group(&id), Err(StoreError::Corrupt(_))));
    // Clé de mauvaise taille.
    fs::write(&path, &text).unwrap();
    assert!(store.open_group(&id).is_ok());
    fs::write(g.dir().join("group.key"), b"court").unwrap();
    assert!(matches!(store.open_group(&id), Err(StoreError::Corrupt(_))));
}

#[test]
fn append_ops_is_all_or_nothing_and_persisted() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b, c) = (testutil::key(1), testutil::key(2), testutil::key(3));
    let mut g = store.create(&create_op(&a, &[b.peer_key()]), GroupKey::random()).unwrap();
    let add_c = g.state().sign_single(GroupOp::AddMember { key: c.peer_key() }, &a).unwrap();
    // Une opération valide suivie d'une invalide : rien n'est appliqué.
    let mut bad = add_c.clone();
    bad.op_seq = 5;
    assert!(g.append_ops(&[add_c.clone(), bad]).is_err());
    assert_eq!(g.state().op_seq, 1);
    assert_eq!(store.open_group(&g.id()).unwrap().state().op_seq, 1);

    assert_eq!(g.append_ops(std::slice::from_ref(&add_c)).unwrap(), 1);
    // Rejouer une opération connue ne change rien ; une autre à la même place est une divergence.
    assert_eq!(g.append_ops(&[add_c]).unwrap(), 0);
    let other = g.state().sign_single(GroupOp::Leave, &b).unwrap();
    let mut forged = other.clone();
    forged.op_seq = 2;
    assert!(matches!(g.append_ops(&[forged]), Err(StoreError::Diverged)));
    g.append_op(&other).unwrap();

    let reopened = store.open_group(&g.id()).unwrap();
    assert_eq!(reopened.state(), g.state());
    assert!(reopened.state().is_member(&c.peer_key()));
    assert!(!reopened.state().is_member(&b.peer_key()));
    assert_eq!(g.ops_after(1, 10).len(), 2);
    assert!(g.ops_after(3, 10).is_empty());
}

#[test]
fn versions_are_validated_persisted_and_reloaded() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b) = (testutil::key(1), testutil::key(2));
    let mut g = store.create(&create_op(&a, &[b.peer_key()]), GroupKey::random()).unwrap();
    let id = g.id();
    let v1 = version(&a, id, 1, None, 0, 1);
    let v2 = version(&b, id, 2, Some(v1.id()), 0, 2);
    let v3 = version(&a, id, 3, Some(v2.id()), 0, 3);
    // Dans le désordre : tout est accepté, parents d'abord.
    let rep = g.add_versions(vec![v3.clone(), v1.clone(), v2.clone(), v1.clone()]).unwrap();
    assert_eq!(rep.added, vec![v1.id(), v2.id(), v3.id()]);
    assert!(rep.rejected.is_empty());
    assert_eq!(g.heads(), vec![v3.id()]);
    assert_eq!(g.versions_after(1, 10).len(), 2);
    // Une version d'un non-membre, ou sans parent connu, est refusée avec une raison.
    let stranger = testutil::key(9);
    let rep = g.add_versions(vec![version(&stranger, id, 1, None, 0, 7)]).unwrap();
    assert_eq!(rep.added.len(), 0);
    assert_eq!(rep.rejected.len(), 1);
    assert!(g.add_version(version(&a, id, 9, Some(VersionId([9; 32])), 0, 8)).is_err());

    let again = store.open_group(&id).unwrap();
    assert_eq!(again.heads(), vec![v3.id()]);
    assert_eq!(again.graph().len(), 3);
    assert!(again.skipped().is_empty());
}

#[test]
fn received_at_est_la_date_locale_de_reception_pas_created_at() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let a = testutil::key(1);
    let mut g = store.create(&create_op(&a, &[]), GroupKey::random()).unwrap();
    let id = g.id();
    // Une version dont l'auteur déclare une date passée (novembre 2023) : reçue à l'instant.
    let v1 = version(&a, id, 1, None, 0, 1);
    assert!(v1.header.created_at < 1_800_000_000 && v1.header.created_at > 1_000_000_000);
    assert_eq!(g.received_at(&v1.id()), None, "inconnue avant l'ajout");
    let before = unix_now();
    g.add_version(v1.clone()).unwrap();
    let got = g.received_at(&v1.id()).expect("reçue");
    assert!(
        got + 5 >= before && got <= unix_now() + 5 && got > v1.header.created_at,
        "date locale, pas created_at : {got}"
    );
    assert_eq!(g.received_at(&VersionId([7; 32])), None);
    // La date survit au rechargement, et suit le fichier.
    let file = g.dir().join("versions").join(format!("{}.json", v1.id()));
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
    let again = store.open_group(&id).unwrap();
    assert_eq!(again.received_at(&v1.id()), Some(1_000_000));
}

#[test]
fn invalid_version_file_is_skipped_but_group_loads() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let a = testutil::key(1);
    let mut g = store.create(&create_op(&a, &[]), GroupKey::random()).unwrap();
    let id = g.id();
    let v1 = version(&a, id, 1, None, 0, 1);
    g.add_version(v1.clone()).unwrap();
    fs::write(g.dir().join("versions").join(format!("{}.json", "0".repeat(64))), b"{pas du json").unwrap();
    // Contenu valide mais sous le mauvais nom.
    fs::write(g.dir().join("versions").join(format!("{}.json", "1".repeat(64))), serde_json::to_vec(&v1).unwrap())
        .unwrap();
    // Fichier géant : refusé sans être lu.
    fs::write(g.dir().join("versions").join(format!("{}.json", "2".repeat(64))), vec![b' '; 70_000]).unwrap();
    let again = store.open_group(&id).unwrap();
    assert_eq!(again.graph().len(), 1);
    assert_eq!(again.skipped().len(), 3);
}

#[test]
fn departed_member_history_is_ingested_only_when_endorsed() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b, c) = (testutil::key(1), testutil::key(2), testutil::key(3));
    let create = create_op(&a, &[b.peer_key()]);
    let id = match &create.op {
        GroupOp::Create { id, .. } => *id,
        _ => unreachable!(),
    };
    // Historique complet : B joue, puis quitte ; A reprend sa lignée ; C arrive.
    let v1 = version(&b, id, 1, None, 0, 1);
    let v2 = version(&a, id, 2, Some(v1.id()), 0, 2);
    let v_orphan = version(&b, id, 3, Some(v2.id()), 0, 3);
    let mut full = store.create(&create, GroupKey::random()).unwrap();
    full.add_versions(vec![v1.clone(), v2.clone()]).unwrap();
    let leave = full.state().sign_single(GroupOp::Leave, &b).unwrap();
    full.append_op(&leave).unwrap();
    let add_c = full.state().sign_single(GroupOp::AddMember { key: c.peer_key() }, &a).unwrap();
    full.append_op(&add_c).unwrap();
    // Relecture : l'ancien membre B n'empêche pas de retrouver sa version.
    let reopened = store.open_group(&id).unwrap();
    assert_eq!(reopened.graph().len(), 2, "{:?}", reopened.skipped());

    // Un nouvel arrivant reçoit la chaîne puis les versions, dont celles de B.
    let tmp2 = dir();
    let store2 = GroupStore::open(tmp2.path()).unwrap();
    let mut newcomer = store2.import(full.ops(), GroupKey::random()).unwrap();
    let rep = newcomer.add_versions(vec![v2.clone(), v1.clone()]).unwrap();
    assert_eq!(rep.added.len(), 2, "{rep:?}");
    assert_eq!(newcomer.heads(), vec![v2.id()]);
    // Une version d'un ancien membre sans descendant d'un membre actuel reste refusée.
    let rep = newcomer.add_versions(vec![v_orphan.clone()]).unwrap();
    assert!(rep.added.is_empty());
    assert_eq!(rep.rejected.len(), 1);
    assert!(newcomer.add_version(v_orphan).is_err());
    // Et sa lignée seule (sans la version du membre actuel) ne passe pas non plus.
    let tmp3 = dir();
    let mut other = GroupStore::open(tmp3.path()).unwrap().import(full.ops(), GroupKey::random()).unwrap();
    let rep = other.add_versions(vec![v1]).unwrap();
    assert!(rep.added.is_empty());
}
