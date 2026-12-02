use super::*;

#[test]
fn insert_rules() {
    let st = group(&[1, 2, 3]);
    let mut g = VersionGraph::new();
    let a = signed(header(&st, 1, 1, None, 0, 1));
    let aid = a.id();
    assert_eq!(g.insert(&st, a.clone()).unwrap(), Inserted::New);
    assert_eq!(g.insert(&st, a).unwrap(), Inserted::AlreadyKnown);
    assert_eq!(g.len(), 1);

    // Auteur non membre, autre groupe, époque future.
    let stranger = SignedVersion::sign(&key(9), header(&st, 9, 1, None, 0, 7)).unwrap();
    assert_eq!(g.insert(&st, stranger).unwrap_err(), VersionError::NotMember);
    let mut other = header(&st, 2, 1, None, 0, 8);
    other.group_id = GroupId([1; 16]);
    assert_eq!(g.insert(&st, signed(other)).unwrap_err(), VersionError::WrongGroup);
    let mut future = header(&st, 2, 2, Some(aid), 1, 9);
    future.epoch = 1;
    assert!(matches!(g.insert(&st, signed(future)).unwrap_err(), VersionError::FutureEpoch { version: 1, current: 0 }));

    // Parent inconnu, mauvais numéro.
    let orphan = signed(header(&st, 2, 3, Some(VersionId([42; 32])), 0, 10));
    assert!(matches!(g.insert(&st, orphan).unwrap_err(), VersionError::ParentUnknown(_)));
    let skip = signed(header(&st, 2, 3, Some(aid), 0, 11));
    assert_eq!(g.insert(&st, skip).unwrap_err(), VersionError::BadNumber { expected: 2, got: 3 });
    let ok = signed(header(&st, 2, 2, Some(aid), 0, 12));
    let okid = ok.id();
    g.insert(&st, ok).unwrap();
    assert_eq!(g.ancestry(&okid), vec![okid, aid]);
    assert!(g.is_ancestor(&aid, &okid));
    assert!(!g.is_ancestor(&okid, &aid));
    assert_eq!(g.children_of(&aid), vec![okid]);
    assert_eq!(g.len(), 2);
}

#[test]
fn fork_and_heads() {
    let st = group(&[1, 2, 3]);
    let mut g = VersionGraph::new();
    assert!(g.heads(&st).is_empty());
    assert!(g.latest_by_number(&st).is_none());
    let v1 = ins(&mut g, &st, 1, 1, None, 1);
    let v2 = ins(&mut g, &st, 1, 2, Some(v1), 2);
    assert_eq!(g.heads(&st).len(), 1);
    assert!(!g.is_fork(&st));
    // Deux joueurs prolongent v2 chacun de leur côté : fourche.
    let a3 = ins(&mut g, &st, 2, 3, Some(v2), 3);
    let b3 = ins(&mut g, &st, 3, 3, Some(v2), 4);
    assert!(g.is_fork(&st));
    let heads: BTreeSet<VersionId> = g.heads(&st).iter().map(|v| v.id()).collect();
    assert_eq!(heads, [a3, b3].into_iter().collect());
    // Plus avancée : v4 sur a3 ; la tête b3 reste (fourche), le plus haut numéro est v4.
    let a4 = ins(&mut g, &st, 2, 4, Some(a3), 5);
    assert_eq!(g.latest_by_number(&st).unwrap().id(), a4);
    assert!(g.is_fork(&st));
    assert_eq!(g.heads(&st).len(), 2);
    // Deux racines : fourche aussi.
    let mut g2 = VersionGraph::new();
    ins(&mut g2, &st, 1, 1, None, 1);
    ins(&mut g2, &st, 2, 1, None, 2);
    assert!(g2.is_fork(&st));
}

#[test]
fn restore_must_match_source_when_known() {
    let st = group(&[1, 2]);
    let mut g = VersionGraph::new();
    let v1 = ins(&mut g, &st, 1, 1, None, 1);
    let v2 = ins(&mut g, &st, 1, 2, Some(v1), 2);
    let src = g.get(&v1).unwrap().header.clone();
    let mut r = header(&st, 2, 3, Some(v2), 0, 3);
    r.kind = VersionKind::Restore { from: v1 };
    r.collection = src.collection;
    r.total_size = src.total_size;
    let r_ok = signed(r.clone());
    g.insert(&st, r_ok).unwrap();
    let mut bad = header(&st, 2, 4, Some(g.heads(&st)[0].id()), 0, 9);
    bad.kind = VersionKind::Restore { from: v1 };
    assert_eq!(g.insert(&st, signed(bad)).unwrap_err(), VersionError::RestoreMismatch);
}

#[test]
fn continue_without_sets_aside_absent_branch() {
    let st0 = group(&[1, 2, 3]);
    let mut g = VersionGraph::new();
    let v1 = ins(&mut g, &st0, 1, 1, None, 1);
    let v2 = ins(&mut g, &st0, 2, 2, Some(v1), 2);
    // L'absent (1) a joué sans que les autres le sachent : v3 sur v2, jamais reçu des autres.
    let absent_v3 = ins(&mut g, &st0, 1, 3, Some(v2), 3);
    // Les membres restants repartent de v2.
    let st1 = continued(&st0, 1, v2, &[2, 3]);
    assert_eq!(st1.epoch, 1);
    // La tête est la version de l'époque 0 sans enfant ... mais l'époque courante n'a pas encore de version : base.
    let heads = g.heads(&st1);
    assert_eq!(heads.len(), 1);
    assert_eq!(heads[0].id(), v2);
    let side = g.side_branches(&st1);
    assert_eq!(side.len(), 1);
    assert_eq!(side[0].tip, absent_v3);
    assert_eq!(side[0].fork_point, Some(v2));
    assert_eq!(side[0].author, pk(1));
    // Une nouvelle version de l'époque 1 sur la base : seule tête ; la branche de l'absent reste de côté.
    let n3 = signed(header(&st1, 2, 3, Some(v2), 1, 20));
    let n3id = n3.id();
    g.insert(&st1, n3).unwrap();
    assert_eq!(g.heads(&st1).iter().map(|v| v.id()).collect::<Vec<_>>(), vec![n3id]);
    assert!(!g.is_fork(&st1));
    let side = g.side_branches(&st1);
    assert_eq!(side.iter().map(|s| s.tip).collect::<Vec<_>>(), vec![absent_v3]);
    // Une version tardive de l'absent, époque 0, est stockée mais jamais tête.
    let late = signed(header(&st1, 1, 4, Some(absent_v3), 0, 21));
    let lid = late.id();
    g.insert(&st1, late).unwrap();
    assert_eq!(g.heads(&st1).len(), 1);
    let side = g.side_branches(&st1);
    assert_eq!(side.iter().map(|s| s.tip).collect::<Vec<_>>(), vec![lid]);
    assert_eq!(side[0].fork_point, Some(v2));
    // Une version de l'époque 1 doit partir de la base de l'époque (ou d'une version de l'époque 1).
    let bad = signed(header(&st1, 2, 4, Some(absent_v3), 1, 22));
    assert_eq!(g.insert(&st1, bad).unwrap_err(), VersionError::BadEpoch);
    let ok = signed(header(&st1, 3, 4, Some(n3id), 1, 23));
    g.insert(&st1, ok).unwrap();
    assert_eq!(g.ancestry(&g.heads(&st1)[0].id()).len(), 4);
}

#[test]
fn base_unknown_then_arriving() {
    let st0 = group(&[1, 2, 3]);
    // Construit la base X en dehors du graphe pour connaître son identifiant.
    let x = signed(header(&st0, 1, 1, None, 0, 1));
    let xid = x.id();
    let st1 = continued(&st0, 3, xid, &[1, 2]);
    let mut g = VersionGraph::new();
    // Parent inconnu mais base de l'époque : accepté.
    let child_ok = signed(header(&st1, 2, 2, Some(xid), 1, 2));
    let cid = child_ok.id();
    g.insert(&st1, child_ok).unwrap();
    // Un enfant au numéro incohérent est aussi accepté (la base est inconnue)…
    let child_bad = signed(header(&st1, 1, 5, Some(xid), 1, 3));
    let bid = child_bad.id();
    g.insert(&st1, child_bad).unwrap();
    // … avec un parent quelconque inconnu, non.
    let nope = signed(header(&st1, 1, 2, Some(VersionId([9; 32])), 1, 4));
    assert!(matches!(g.insert(&st1, nope).unwrap_err(), VersionError::ParentUnknown(_)));
    assert_eq!(g.heads(&st1).len(), 2);
    // La base arrive : l'enfant incohérent disparaît, l'autre reste.
    g.insert(&st1, x).unwrap();
    assert!(g.contains(&cid));
    assert!(!g.contains(&bid));
    assert_eq!(g.heads(&st1).iter().map(|v| v.id()).collect::<Vec<_>>(), vec![cid]);
}

#[test]
fn latest_checkpoint_by_author() {
    let st = group(&[1, 2]);
    let mut g = VersionGraph::new();
    let v1 = ins(&mut g, &st, 1, 1, None, 1);
    let mut c = header(&st, 2, 2, Some(v1), 0, 2);
    c.kind = VersionKind::Checkpoint;
    let c1 = signed(c);
    let c1id = c1.id();
    g.insert(&st, c1).unwrap();
    let mut c = header(&st, 2, 3, Some(c1id), 0, 3);
    c.kind = VersionKind::Checkpoint;
    let c2 = signed(c);
    let c2id = c2.id();
    g.insert(&st, c2).unwrap();
    assert_eq!(g.latest_checkpoint_by(&st, &pk(2)).unwrap().id(), c2id);
    assert!(g.latest_checkpoint_by(&st, &pk(1)).is_none());
}

#[test]
fn version_cap() {
    // Le plafond est testé via un graphe artificiellement rempli, pour ne pas signer 50 000 versions.
    let st = group(&[1]);
    let mut g = VersionGraph::new();
    let v1 = signed(header(&st, 1, 1, None, 0, 1));
    for i in 0..MAX_VERSIONS {
        let mut id = [0u8; 32];
        id[..8].copy_from_slice(&(i as u64).to_be_bytes());
        id[31] = 0xAA;
        g.versions.insert(VersionId(id), v1.clone());
    }
    let v2 = signed(header(&st, 1, 1, None, 0, 2));
    assert_eq!(g.insert(&st, v2).unwrap_err(), VersionError::TooManyVersions);
}
