use super::*;

fn claim_of(st: &GroupState, holder: u8, base: Option<(VersionId, u64)>) -> Claim {
    Claim::of(&Lease::new(st.id, pk(holder), base))
}

#[test]
fn le_temoin_garde_le_premier_claim_comme_verrou() {
    let st = group(&[1, 2, 3]);
    let g = VersionGraph::new();
    let mut w = LeaseTable::new();
    let t0 = Instant::now();
    let (a, b) = (claim_of(&st, 1, None), claim_of(&st, 2, None));
    assert_eq!(w.claim(&st, &g, &pk(1), &a, t0), Ok(ClaimReply::Ack));
    // Le même claim rejoué reste acquitté ; un second claim est un conflit, avec le claim gardé.
    assert_eq!(w.claim(&st, &g, &pk(1), &a, t0 + secs(1)), Ok(ClaimReply::Ack));
    let Ok(ClaimReply::Conflict(c)) = w.claim(&st, &g, &pk(2), &b, t0 + secs(1)) else { panic!("conflit attendu") };
    assert_eq!((c.kind, c.holder, c.lease_id), (ConflictKind::Claim, pk(1), a.lease_id));
    // Le verrou tombe 90 s après le claim, à défaut de bail.
    assert_eq!(w.claim(&st, &g, &pk(2), &b, t0 + secs(91)), Ok(ClaimReply::Ack));
    // Un claim d'un autre que son titulaire, d'un non-membre, d'une autre époque : refusé.
    assert_eq!(w.claim(&st, &g, &pk(3), &a, t0), Err(LeaseError::SenderMismatch));
    let mut x = claim_of(&st, 3, None);
    x.epoch = 4;
    assert_eq!(w.claim(&st, &g, &pk(3), &x, t0), Err(LeaseError::WrongEpoch));
    assert_eq!(w.claim(&st, &g, &pk(9), &claim_of(&st, 9, None), t0), Err(LeaseError::NotMember));
}

#[test]
fn le_verrou_tombe_au_premier_bail_starting_ou_au_release() {
    let st = group(&[1, 2, 3]);
    let g = VersionGraph::new();
    let t0 = Instant::now();
    let mut w = LeaseTable::new();
    let l = Lease::starting(st.id, pk(1), None).signed(&key(1));
    let a = Claim::of(&l);
    w.claim(&st, &g, &pk(1), &a, t0).unwrap();
    assert!(w.locked_claim(&st.id, t0).is_some());
    // Le premier bail Starting de cette partie remplace le verrou : le bail lui-même protège.
    assert_eq!(obs(&mut w, &st, &pk(1), l, t0 + secs(2)), Ok(Observed::Accepted));
    assert!(w.locked_claim(&st.id, t0 + secs(2)).is_none());
    let Ok(ClaimReply::Conflict(c)) = w.claim(&st, &g, &pk(2), &claim_of(&st, 2, None), t0 + secs(3)) else { panic!() };
    assert_eq!((c.kind, c.holder), (ConflictKind::Lease, pk(1)));
    // Un candidat qui renonce relâche son verrou (LeaseRelease de son lease_id).
    let mut w2 = LeaseTable::new();
    w2.claim(&st, &g, &pk(1), &a, t0).unwrap();
    w2.release_lease(&st.id, &pk(1), &a.lease_id, 0, t0 + secs(1));
    assert_eq!(w2.claim(&st, &g, &pk(2), &claim_of(&st, 2, None), t0 + secs(2)), Ok(ClaimReply::Ack));
}

#[test]
fn deux_candidats_simultanes_un_seul_obtient_le_quorum() {
    // 3 membres : A (1) et B (2) candidats, C (3) témoin. Le témoin n'acquitte que le premier ; chaque candidat
    // verrouille son propre claim chez lui, donc il refuse l'autre.
    let st = group(&[1, 2, 3]);
    let g = VersionGraph::new();
    let t0 = Instant::now();
    let (ca, cb) = (claim_of(&st, 1, None), claim_of(&st, 2, None));
    let (mut ta, mut tb, mut tc) = (LeaseTable::new(), LeaseTable::new(), LeaseTable::new());
    assert!(ta.lock_own_claim(&g, &ca, t0).is_none());
    assert!(tb.lock_own_claim(&g, &cb, t0).is_none());
    let reply = |t: &mut LeaseTable, from: u8, c: &Claim| t.claim(&st, &g, &pk(from), c, t0).unwrap();
    // Les claims s'entrecroisent ; C voit B en premier.
    let (b_at_c, a_at_c) = (reply(&mut tc, 2, &cb), reply(&mut tc, 1, &ca));
    let (a_at_b, b_at_a) = (reply(&mut tb, 1, &ca), reply(&mut ta, 2, &cb));
    assert_eq!(b_at_c, ClaimReply::Ack);
    let (mut acks_a, mut conf_a, mut acks_b, mut conf_b) = (0, vec![], 0, vec![]);
    for r in [a_at_c, b_at_a] {
        match r {
            ClaimReply::Ack => acks_a += 1,
            ClaimReply::Conflict(c) => conf_a.push(c),
        }
    }
    for r in [b_at_c, a_at_b] {
        match r {
            ClaimReply::Ack => acks_b += 1,
            ClaimReply::Conflict(c) => conf_b.push(c),
        }
    }
    let out_a = claim_outcome(&ca, 3, acks_a, &conf_a, &g);
    let out_b = claim_outcome(&cb, 3, acks_b, &conf_b, &g);
    assert!(matches!(out_b, ClaimOutcome::Safe { acks: 2 }), "B a C et lui-même : {out_b:?}");
    assert!(matches!(out_a, ClaimOutcome::Conflict(_)), "A n'a que lui-même et cède : {out_a:?}");
}

#[test]
fn quorum_sur_ou_au_mieux() {
    let st = group(&[1, 2, 3, 4, 5]);
    let g = VersionGraph::new();
    let c = claim_of(&st, 1, None);
    assert_eq!(majority(1), 1);
    assert_eq!(majority(2), 2);
    assert_eq!(majority(4), 3);
    assert_eq!(majority(5), 3);
    // 5 membres : moi + 2 acquittements = 3 : sûr ; moi + 1 = 2 : au mieux ; seul : au mieux.
    assert_eq!(claim_outcome(&c, 5, 2, &[], &g), ClaimOutcome::Safe { acks: 3 });
    assert_eq!(claim_outcome(&c, 5, 1, &[], &g), ClaimOutcome::BestEffort { acks: 2, needed: 3, members: 5 });
    assert_eq!(claim_outcome(&c, 5, 0, &[], &g), ClaimOutcome::BestEffort { acks: 1, needed: 3, members: 5 });
    // Groupe à 2 : la majorité stricte est 2, un candidat seul reste « au mieux » ; un groupe d'un seul membre est sûr.
    assert!(matches!(claim_outcome(&c, 2, 0, &[], &g), ClaimOutcome::BestEffort { .. }));
    assert_eq!(claim_outcome(&c, 2, 1, &[], &g), ClaimOutcome::Safe { acks: 2 });
    assert_eq!(claim_outcome(&c, 1, 0, &[], &g), ClaimOutcome::Safe { acks: 1 });
    // Un bail déjà connu d'un autre l'emporte toujours, même avec la majorité des acquittements.
    let lease_conflict = ClaimConflict {
        kind: ConflictKind::Lease,
        holder: pk(2),
        lease_id: [3; 16],
        base_version: None,
        base_number: 0,
    };
    assert!(matches!(claim_outcome(&c, 5, 4, std::slice::from_ref(&lease_conflict), &g), ClaimOutcome::Conflict(_)));
    // Un claim concurrent : si je le bats au départage sans majorité, au mieux ; sinon je cède.
    let other = |holder: u8| ClaimConflict {
        kind: ConflictKind::Claim,
        holder: pk(holder),
        lease_id: [9; 16],
        base_version: None,
        base_number: 0,
    };
    let (lo, hi) = if pk(1) < pk(2) { (1, 2) } else { (2, 1) };
    let (c_lo, c_hi) = (claim_of(&st, lo, None), claim_of(&st, hi, None));
    assert!(matches!(claim_outcome(&c_lo, 5, 1, &[other(hi)], &g), ClaimOutcome::BestEffort { .. }));
    assert!(matches!(claim_outcome(&c_hi, 5, 1, &[other(lo)], &g), ClaimOutcome::Conflict(_)));
    // La majorité garde le dessus sur un claim concurrent.
    assert!(matches!(claim_outcome(&c_hi, 5, 2, &[other(lo)], &g), ClaimOutcome::Safe { .. }));
}

#[test]
fn depart_par_ascendance_puis_fourche_puis_cle_jamais_par_le_numero() {
    let st = group(&[1, 2, 3, 4]);
    let (mut g, ids) = chain(&st, 3);
    // Une branche : v2' (numéro 2) fils de ids[0], donc fourche avec ids[1] et ids[2].
    let h = VersionHeader {
        group_id: st.id,
        number: 2,
        parent: Some(ids[0]),
        epoch: 0,
        author: pk(2),
        pack_hash: "ab".repeat(32),
        created_at: 50,
        played_secs: 0,
        kind: VersionKind::Checkpoint,
        collection: [0x77; 32],
        total_size: 1,
    };
    let side = SignedVersion::sign(&key(2), h).unwrap();
    let side_id = side.id();
    g.insert(&st, side).unwrap();
    let (v1, v2, v3) = (Some(ids[0]), Some(ids[1]), Some(ids[2]));
    let (p1, p4) = (pk(1), pk(4));
    // Descendante gagne, quelle que soit la clé et le numéro déclaré.
    assert_eq!(duel((&p4, &v3), (&p1, &v1), &g), (true, false));
    assert_eq!(duel((&p1, &v1), (&p4, &v3), &g), (false, false));
    assert_eq!(duel((&p4, &v3), (&p1, &v2), &g), (true, false));
    // Branches différentes : fourche, plus petite clé, drapeau levé (même si l'autre a un numéro plus grand).
    assert_eq!(compare_bases(&Some(side_id), &v3, &g), BaseOrder::Fork);
    assert_eq!(duel((&p1, &Some(side_id)), (&p4, &v3), &g), (true, true));
    assert_eq!(duel((&p4, &v3), (&p1, &Some(side_id)), &g), (false, true));
    // Bases égales : plus petite clé, pas de fourche.
    assert_eq!(duel((&p1, &v2), (&p4, &v2), &g), (true, false));
    assert_eq!(duel((&p4, &v2), (&p1, &v2), &g), (false, false));
    // Base inconnue de nous : aucun avantage.
    let unknown = Some(VersionId([0xdd; 32]));
    assert_eq!(compare_bases(&unknown, &v3, &g), BaseOrder::Equal);
    // arbitrate_marked lève le drapeau de fourche.
    let mine = Lease::new(st.id, p1, Some((side_id, 2)));
    let theirs = Lease::new(st.id, p4, Some((ids[2], 3)));
    assert_eq!(arbitrate_marked(&mine, std::slice::from_ref(&theirs), &g), (Arbitration::Keep, true));
    assert_eq!(arbitrate_marked(&theirs, std::slice::from_ref(&mine), &g), (Arbitration::Yield { to: p1 }, true));
    let same = Lease::new(st.id, p4, Some((side_id, 2)));
    assert_eq!(arbitrate_marked(&mine, &[same], &g), (Arbitration::Keep, false));
}
