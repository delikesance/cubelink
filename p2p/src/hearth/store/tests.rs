use super::super::model::{testutil, GroupOp, HearthSigner};
use super::super::version::{VersionHeader, VersionKind};
use super::*;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn create_op(owner: &ed25519_dalek::SigningKey, others: &[PeerKey]) -> SignedOp {
    let set: BTreeSet<PeerKey> = others.iter().copied().collect();
    SignedOp::create(owner, GroupId::random(), "Les copains", testutil::pack(), &set).unwrap()
}

fn version(
    signer: &ed25519_dalek::SigningKey,
    group: GroupId,
    number: u64,
    parent: Option<VersionId>,
    epoch: u64,
    tag: u8,
) -> SignedVersion {
    let header = VersionHeader {
        group_id: group,
        number,
        parent,
        epoch,
        author: signer.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 1_700_000_000 + number,
        played_secs: 60,
        kind: VersionKind::Session,
        collection: [tag; 32],
        total_size: 10,
    };
    SignedVersion::sign(signer, header).unwrap()
}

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

#[test]
fn proposals_persist_merge_and_finalize() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b, c) = (testutil::key(1), testutil::key(2), testutil::key(3));
    let mut g = store.create(&create_op(&a, &[b.peer_key(), c.peer_key()]), GroupKey::random()).unwrap();
    // Passe à la majorité : le créateur part ; B et C restent.
    let leave = g.state().sign_single(GroupOp::Leave, &a).unwrap();
    g.append_op(&leave).unwrap();
    let d = testutil::key(4);
    let p = Proposal::new(g.state(), GroupOp::AddMember { key: d.peer_key() }).unwrap();
    let mut by_b = p.clone();
    by_b.vote(g.state(), &b).unwrap();
    let st = g.put_proposal(by_b, &b.peer_key()).unwrap();
    assert_eq!((st.approvals, st.needed, st.ready), (1, 2, false));
    // Les votes de deux copies se fusionnent.
    let mut by_c = p.clone();
    by_c.vote(g.state(), &c).unwrap();
    let st = g.put_proposal(by_c, &c.peer_key()).unwrap();
    assert_eq!((st.approvals, st.ready), (2, true));
    assert_eq!(store.open_group(&g.id()).unwrap().proposals().count(), 1);
    // Un vote sur une proposition inconnue est refusé.
    assert!(matches!(g.add_vote(&[7; 32], b.peer_key(), p.sign(&b)), Err(StoreError::UnknownProposal)));
    let op = g.finalize(&p.id()).unwrap();
    assert!(g.state().is_member(&d.peer_key()));
    assert_eq!(op.op_seq, g.state().op_seq);
    assert_eq!(g.proposals().count(), 0, "la proposition aboutie est retirée du disque");
    assert_eq!(store.open_group(&g.id()).unwrap().proposals().count(), 0);
}

/// Base d'un `ContinueWithout` : en réception on n'exige qu'une base de l'époque courante (une base ancêtre est
/// légitime) ; avant de signer, elle doit être complète ici et sans descendant complet.
#[test]
fn la_base_du_continue_without_doit_etre_complete_et_sans_descendant_complet() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b, c) = (testutil::key(1), testutil::key(2), testutil::key(3));
    let mut g = store.create(&create_op(&a, &[b.peer_key(), c.peer_key()]), GroupKey::random()).unwrap();
    let id = g.id();
    // n° 1 et 2 de Bob, n° 3 de Chloé (l'absente) dont personne n'a le contenu.
    let v1 = version(&b, id, 1, None, 0, 1);
    let v2 = version(&b, id, 2, Some(v1.id()), 0, 2);
    let v3 = version(&c, id, 3, Some(v2.id()), 0, 3);
    g.add_versions(vec![v1.clone(), v2.clone(), v3.clone()]).unwrap();
    let op = |base: &SignedVersion| GroupOp::ContinueWithout {
        absent: c.peer_key(),
        base_version: base.id(),
        absent_since: 0,
        at: 0,
    };
    let has = |ok: &'static [u8]| move |v: &SignedVersion| ok.contains(&v.header.collection[0]);

    // Réception (pas de prédicat) : une base ancêtre, qui a des enfants, passe ; une base inconnue aussi.
    g.check_continue_base(&op(&v2), false, None).unwrap();
    g.check_continue_base(&op(&v3), false, None).unwrap();
    let unknown =
        GroupOp::ContinueWithout { absent: c.peer_key(), base_version: VersionId([9; 32]), absent_since: 0, at: 0 };
    g.check_continue_base(&unknown, false, None).unwrap();
    assert!(g.check_continue_base(&unknown, true, None).is_err(), "avant de signer, la base doit être connue");

    // Avant de signer : la tête n° 3 est incomplète, la n° 2 complète et sans descendant complet : elle passe.
    let have = has(&[1, 2]);
    g.check_continue_base(&op(&v2), true, Some(&have)).unwrap();
    // La n° 3 (contenu absent) est refusée : repartir d'elle ne débloquerait rien.
    let err = g.check_continue_base(&op(&v3), true, Some(&have)).unwrap_err().to_string();
    assert!(err.contains("pas complet"), "{err}");
    // La n° 1 est complète mais la n° 2, complète aussi, en descend : on repart de celle-là.
    let err = g.check_continue_base(&op(&v1), true, Some(&have)).unwrap_err().to_string();
    assert!(err.contains("plus récente et complète"), "{err}");
    // Un votant qui n'a que la n° 1 la signe : il n'a pas de descendant complet.
    let only_first = has(&[1]);
    g.check_continue_base(&op(&v1), true, Some(&only_first)).unwrap();
    // Un votant qui a tout refuse une base antérieure.
    let all = has(&[1, 2, 3]);
    assert!(g.check_continue_base(&op(&v2), true, Some(&all)).is_err());
    g.check_continue_base(&op(&v3), true, Some(&all)).unwrap();
    // Les autres opérations ne sont pas concernées.
    g.check_continue_base(&GroupOp::Leave, true, Some(&has(&[]))).unwrap();
}

#[test]
fn un_membre_ne_peut_pas_saturer_les_propositions() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b, c) = (testutil::key(1), testutil::key(2), testutil::key(3));
    let mut g = store.create(&create_op(&a, &[b.peer_key(), c.peer_key()]), GroupKey::random()).unwrap();
    let t0 = 1_000_000u64;
    let junk = |g: &Group, n: u8| {
        let mut p = Proposal::new(g.state(), GroupOp::AddMember { key: testutil::key(100 + n).peer_key() }).unwrap();
        p.vote(g.state(), &b).unwrap();
        p
    };
    // Cinq `Propose` par heure et par clé : le sixième est refusé.
    for n in 0..MAX_PROPOSE_PER_HOUR as u8 {
        g.put_proposal_at(junk(&g, n), &b.peer_key(), t0 + u64::from(n)).unwrap();
    }
    assert!(matches!(g.put_proposal_at(junk(&g, 9), &b.peer_key(), t0 + 10), Err(StoreError::TooManyProposals)));
    // Une proposition honnête passe, puis M recommence une heure plus tard : le plafond du groupe évince
    // les siennes (les plus anciennes), jamais celle du créateur.
    let mut honest = Proposal::new(g.state(), GroupOp::RemoveMember { key: b.peer_key() }).unwrap();
    honest.vote(g.state(), &a).unwrap();
    let honest_id = honest.id();
    g.put_proposal_at(honest, &a.peer_key(), t0 + 20).unwrap();
    for n in 10..10 + MAX_PROPOSE_PER_HOUR as u8 {
        g.put_proposal_at(junk(&g, n), &b.peer_key(), t0 + 3700 + u64::from(n)).unwrap();
    }
    assert_eq!(g.proposals().count(), MAX_PROPOSALS);
    assert!(g.proposal(&honest_id).is_some(), "la proposition du créateur n'est pas évincée par le bruit de M");
    // Le retrait de M reste donc possible.
    let st = g.put_proposal_at(g.proposal(&honest_id).unwrap().clone(), &a.peer_key(), t0 + 3800).unwrap();
    assert_eq!(st.id, honest_id);
}

#[test]
fn une_proposition_sans_signature_de_son_auteur_est_refusee_et_la_nouvelle_remplace_l_ancienne() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b) = (testutil::key(1), testutil::key(2));
    let mut g = store.create(&create_op(&a, &[b.peer_key()]), GroupKey::random()).unwrap();
    let t0 = 5_000u64;
    let bare = Proposal::new(g.state(), GroupOp::AddMember { key: testutil::key(50).peer_key() }).unwrap();
    assert!(matches!(g.put_proposal_at(bare.clone(), &b.peer_key(), t0), Err(StoreError::ProposerNotSigned)));
    // Signée par un autre que l'émetteur : refusée aussi.
    let mut by_a = bare;
    by_a.vote(g.state(), &a).unwrap();
    assert!(matches!(g.put_proposal_at(by_a, &b.peer_key(), t0), Err(StoreError::ProposerNotSigned)));
    // Même auteur, même cible (le modpack) : la seconde remplace la première.
    let pack = |mc: &str| {
        let mut pk = testutil::pack();
        pk.minecraft = mc.into();
        GroupOp::PackUpdate { pack: pk }
    };
    let mut first = Proposal::new(g.state(), pack("1.20.1")).unwrap();
    first.vote(g.state(), &b).unwrap();
    let first_id = first.id();
    g.put_proposal_at(first, &b.peer_key(), t0).unwrap();
    let mut second = Proposal::new(g.state(), pack("1.20.4")).unwrap();
    second.vote(g.state(), &b).unwrap();
    let second_id = second.id();
    g.put_proposal_at(second, &b.peer_key(), t0 + 1).unwrap();
    assert!(g.proposal(&first_id).is_none() && g.proposal(&second_id).is_some());
    assert_eq!(g.proposals().count(), 1);
    assert!(!g.dir().join("proposals").join(format!("{}.json", hex::encode(first_id))).exists());
}

#[test]
fn une_proposition_expire_apres_quatorze_jours() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b) = (testutil::key(1), testutil::key(2));
    let mut g = store.create(&create_op(&a, &[b.peer_key()]), GroupKey::random()).unwrap();
    let t0 = 10_000u64;
    let mut p = Proposal::new(g.state(), GroupOp::AddMember { key: testutil::key(60).peer_key() }).unwrap();
    p.vote(g.state(), &b).unwrap();
    let id = p.id();
    g.put_proposal_at(p, &b.peer_key(), t0).unwrap();
    // Une autre proposition, reçue juste avant l'échéance : la première est encore là.
    let mut q = Proposal::new(g.state(), GroupOp::AddMember { key: testutil::key(61).peer_key() }).unwrap();
    q.vote(g.state(), &a).unwrap();
    g.put_proposal_at(q.clone(), &a.peer_key(), t0 + PROPOSAL_TTL_SECS).unwrap();
    assert!(g.proposal(&id).is_some());
    let mut r = Proposal::new(g.state(), GroupOp::AddMember { key: testutil::key(62).peer_key() }).unwrap();
    r.vote(g.state(), &a).unwrap();
    g.put_proposal_at(r, &a.peer_key(), t0 + PROPOSAL_TTL_SECS + 1).unwrap();
    assert!(g.proposal(&id).is_none(), "plus de 14 jours : retirée");
    assert_eq!(g.proposals().count(), 2);
}

#[test]
fn stale_proposal_is_dropped_when_chain_advances() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let (a, b, c) = (testutil::key(1), testutil::key(2), testutil::key(3));
    let mut g = store.create(&create_op(&a, &[b.peer_key()]), GroupKey::random()).unwrap();
    let mut p = Proposal::new(g.state(), GroupOp::AddMember { key: c.peer_key() }).unwrap();
    p.vote(g.state(), &a).unwrap();
    let old_id = p.id();
    g.put_proposal(p, &a.peer_key()).unwrap();
    let other = g
        .state()
        .sign_single(
            GroupOp::PackUpdate {
                pack: {
                    let mut pk = testutil::pack();
                    pk.minecraft = "1.20.1".into();
                    pk
                },
            },
            &a,
        )
        .unwrap();
    g.append_op(&other).unwrap();
    assert!(g.proposal(&old_id).is_none());
    assert!(!g.dir().join("proposals").join(format!("{}.json", hex::encode(old_id))).exists());
}

#[test]
fn delete_and_key_rotation() {
    let tmp = dir();
    let store = GroupStore::open(tmp.path()).unwrap();
    let a = testutil::key(1);
    let mut g = store.create(&create_op(&a, &[]), GroupKey::random()).unwrap();
    let fresh = GroupKey::random();
    g.set_key(fresh.clone()).unwrap();
    assert_eq!(store.open_group(&g.id()).unwrap().key(), &fresh);
    let id = g.id();
    store.delete(&id).unwrap();
    assert!(matches!(store.open_group(&id), Err(StoreError::NotFound)));
    assert!(store.list().unwrap().is_empty());
    assert!(matches!(store.delete(&id), Err(StoreError::NotFound)));
    // Aucun résidu temporaire.
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}
