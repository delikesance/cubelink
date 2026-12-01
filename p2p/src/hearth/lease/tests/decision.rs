use super::*;

#[test]
fn arbitrate_phase_then_ancestry_then_key() {
    let st = group(&[1, 2, 3, 4]);
    let (g, ids) = chain(&st, 3);
    let at = |holder: u8, n: usize| Lease::new(st.id, pk(holder), Some((ids[n - 1], n as u64)));
    let none = VersionGraph::new();
    // La partie qui part de la version la plus avancée l'emporte, quelle que soit la clé.
    let (a, b) = (at(1, 3), at(2, 2));
    let c = Lease::new(st.id, pk(3), None);
    assert_eq!(arbitrate(&b, &[a.clone(), c.clone()], &g), Arbitration::Yield { to: pk(1) });
    assert_eq!(arbitrate(&a, &[b.clone(), c.clone()], &g), Arbitration::Keep);
    let hi = at(4, 3);
    assert_eq!(
        arbitrate(&hi, std::slice::from_ref(&b), &g),
        Arbitration::Keep,
        "la base la plus avancée gagne malgré la plus grande clé"
    );
    // Un bail sans base ne gagne jamais contre un bail qui en a une, même avec la plus petite clé.
    let sans_base = Lease::new(st.id, pk(1), None);
    assert_eq!(arbitrate(&sans_base, std::slice::from_ref(&b), &g), Arbitration::Yield { to: pk(2) });
    assert_eq!(arbitrate(&b, &[sans_base], &g), Arbitration::Keep);
    // À base égale, la plus petite clé.
    let (lo, hi) = if pk(1) < pk(4) { (at(1, 3), at(4, 3)) } else { (at(4, 3), at(1, 3)) };
    assert_eq!(arbitrate(&lo, std::slice::from_ref(&hi), &g), Arbitration::Keep);
    assert_eq!(arbitrate(&hi, std::slice::from_ref(&lo), &g), Arbitration::Yield { to: lo.holder });
    // Un serveur prêt l'emporte sur un serveur en préparation, même avec une plus grande clé.
    let starting = Lease::starting(st.id, pk(1), Some((ids[2], 3)));
    let ready = Lease::new(st.id, pk(4), Some((ids[2], 3)));
    assert_eq!(arbitrate(&starting, std::slice::from_ref(&ready), &g), Arbitration::Yield { to: pk(4) });
    assert_eq!(arbitrate(&ready, &[starting], &g), Arbitration::Keep);
    // Bases inconnues de nous : aucun avantage, plus petite clé.
    let (x, y) = (
        Lease::new(st.id, pk(2), Some((VersionId([9; 32]), 99))),
        Lease::new(st.id, pk(3), Some((VersionId([8; 32]), 1))),
    );
    assert_eq!(arbitrate(&y, std::slice::from_ref(&x), &none), Arbitration::Yield { to: pk(2) });
    // Seul, son propre bail dans la liste, ou bail d'un autre groupe : je garde.
    assert_eq!(arbitrate(&a, &[], &g), Arbitration::Keep);
    assert_eq!(arbitrate(&a, std::slice::from_ref(&a), &g), Arbitration::Keep);
    let mut foreign = c;
    foreign.group_id = GroupId([1; 16]);
    assert_eq!(arbitrate(&a, &[foreign], &g), Arbitration::Keep);
}

#[test]
fn decide_join_when_other_holds_lease() {
    let st = group(&[1, 2, 3]);
    let mut i = input(1);
    i.leases = vec![lease(&st, 2, Some((1, 3)))];
    i.online = vec![online(2, pt(0, 3))];
    i.my_latest = pt(0, 1); // même plus ancien : on rejoint d'abord (la synchro viendra à la fin)
    assert_eq!(decide(&i), Decision::Join(pk(2)));
    // Mon propre bail ne compte pas.
    let mut j = input(1);
    j.leases = vec![lease(&st, 1, None)];
    j.online = vec![online(2, None)];
    assert_eq!(decide(&j), Decision::Host);
    // Deux baux : le gagnant du départage.
    let mut k = input(1);
    k.leases = vec![lease(&st, 3, Some((1, 4))), lease(&st, 2, Some((1, 5)))];
    assert_eq!(decide(&k), Decision::Join(pk(3)), "le premier de la liste classée");
    // Un bail l'emporte sur une partie mal terminée et sur « bloqué ».
    let mut m = input(1);
    m.leases = vec![lease(&st, 2, None)];
    m.unclean = vec![UncleanLease { holder: pk(3), last_checkpoint: None }];
    assert_eq!(decide(&m), Decision::Join(pk(2)));
}

#[test]
fn decide_sync_before_host() {
    let mut i = input(1);
    i.my_latest = pt(0, 3);
    i.online = vec![online(2, pt(0, 3)), online(3, pt(0, 5)), online(4, pt(0, 5))];
    let expect = if pk(3) < pk(4) { pk(3) } else { pk(4) };
    assert_eq!(decide(&i), Decision::Sync(expect));
    // Je n'ai rien, un membre a quelque chose.
    let mut j = input(1);
    j.online = vec![online(2, pt(0, 1))];
    assert_eq!(decide(&j), Decision::Sync(pk(2)));
    // Une époque plus récente l'emporte sur un numéro plus grand.
    let mut k = input(1);
    k.my_latest = pt(0, 9);
    k.online = vec![online(2, pt(1, 3))];
    assert_eq!(decide(&k), Decision::Sync(pk(2)));
    // Aucun n'est plus avancé : on héberge.
    let mut h = input(1);
    h.my_latest = pt(0, 5);
    h.online = vec![online(2, pt(0, 5)), online(3, pt(0, 4)), online(4, None)];
    assert_eq!(decide(&h), Decision::Host);
    // La synchro passe avant « partie mal terminée » (le point de reprise est peut-être chez lui).
    h.online = vec![online(2, pt(0, 6))];
    h.unclean = vec![UncleanLease { holder: pk(3), last_checkpoint: None }];
    assert_eq!(decide(&h), Decision::Sync(pk(2)));
}

#[test]
fn decide_blocked_offline() {
    let i = input(1);
    assert_eq!(decide(&i), Decision::Blocked);
    let mut j = input(1);
    j.my_latest = pt(0, 4);
    assert_eq!(decide(&j), Decision::Blocked, "même avec la dernière version : pas de jeu hors ligne");
    // Moi seul « en ligne » ne compte pas.
    j.online = vec![online(1, pt(0, 4))];
    assert_eq!(decide(&j), Decision::Blocked);
    // Une autre source ou un groupe solo débloquent.
    j.other_source = true;
    assert_eq!(decide(&j), Decision::Host);
    let mut s = input(1);
    s.solo = true;
    assert_eq!(decide(&s), Decision::Host);
    // Bloqué passe avant « mal terminée » : personne n'est joignable pour reprendre.
    let mut u = input(1);
    u.unclean = vec![UncleanLease { holder: pk(2), last_checkpoint: None }];
    assert_eq!(decide(&u), Decision::Blocked);
}

#[test]
fn decide_unclean() {
    let cp = Some(VersionId([8; 32]));
    let mut i = input(1);
    i.my_latest = pt(0, 4);
    i.online = vec![online(3, pt(0, 4))];
    i.unclean = vec![UncleanLease { holder: pk(2), last_checkpoint: cp }];
    assert_eq!(decide(&i), Decision::Unclean { holder: pk(2), last_checkpoint: cp });
    // Ma propre partie mal terminée ne bloque pas mon prochain lancement.
    i.unclean = vec![UncleanLease { holder: pk(1), last_checkpoint: cp }];
    assert_eq!(decide(&i), Decision::Host);
}

#[test]
fn decide_from_uses_table_and_graph() {
    let st = group(&[1, 2, 3]);
    let mut g = VersionGraph::new();
    let mut h = VersionHeader {
        group_id: st.id,
        number: 1,
        parent: None,
        epoch: 0,
        author: pk(2),
        pack_hash: "ab".repeat(32),
        created_at: 1,
        played_secs: 0,
        kind: VersionKind::Checkpoint,
        collection: [1; 32],
        total_size: 1,
    };
    let v1 = SignedVersion::sign(&key(2), h.clone()).unwrap();
    let v1id = v1.id();
    g.insert(&st, v1).unwrap();
    h.number = 2;
    h.parent = Some(v1id);
    h.created_at = 2;
    h.collection = [2; 32];
    let v2 = SignedVersion::sign(&key(2), h).unwrap();
    let v2id = v2.id();
    g.insert(&st, v2).unwrap();

    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    let on = ProbeRound {
        answers: vec![OnlineMember { key: pk(3), latest: pt(0, 2) }, OnlineMember { key: pk(9), latest: pt(5, 5) }],
        unreachable: vec![pk(2)],
        elapsed: secs(1),
    };
    // Rien en cours, tous à jour : héberger (le membre 9 n'est pas du groupe, ignoré).
    assert_eq!(g.latest_by_number(&st).map(|v| v.header.point()), pt(0, 2));
    assert_eq!(decide_from(&st, &g, &t, &pk(1), &on, false, t0), Decision::Host);
    // Partie mal terminée de 2 : son dernier point de reprise est v2.
    obs(&mut t, &st, &pk(2), lease(&st, 2, Some((1, 1))), t0).unwrap();
    assert_eq!(
        decide_from(&st, &g, &t, &pk(1), &on, false, t0 + secs(100)),
        Decision::Unclean { holder: pk(2), last_checkpoint: Some(v2id) }
    );
    // Bail valide : rejoindre.
    assert_eq!(decide_from(&st, &g, &t, &pk(1), &on, false, t0 + secs(10)), Decision::Join(pk(2)));
}

#[test]
fn auto_exclusion_selon_les_ecarts_d_horloge() {
    let clock = ManualClock::default();
    let mut f = HostFence::new(&clock);
    // Renouvellement normal : 30 s sur les deux horloges.
    clock.advance(secs(30));
    assert_eq!(f.check(&clock), FenceVerdict::Renew);
    f.mark(&clock);
    // Veille de 10 minutes : l'horloge murale avance, pas la monotone (écart > 60 s).
    clock.advance(secs(30));
    clock.advance_wall(secs(600));
    assert!(matches!(f.check(&clock), FenceVerdict::Excluded(FenceReason::ClockSkew { skew_secs: 600 })));
    f.mark(&clock);
    // Horloge murale reculée de plus de 60 s : exclu aussi.
    clock.advance(secs(30));
    clock.rewind_wall(secs(120));
    assert!(matches!(f.check(&clock), FenceVerdict::Excluded(FenceReason::ClockSkew { .. })));
    f.mark(&clock);
    // Un écart de 60 s pile ne suffit pas ; 61 s oui.
    clock.advance(secs(30));
    clock.advance_wall(secs(60));
    assert_eq!(f.check(&clock), FenceVerdict::Renew);
    clock.advance_wall(secs(1));
    assert!(matches!(f.check(&clock), FenceVerdict::Excluded(_)));
    f.mark(&clock);
    // Plus de `ttl` s depuis le dernier renouvellement, même sur les deux horloges : exclu (le bail a expiré).
    clock.advance(secs(90));
    assert_eq!(f.check(&clock), FenceVerdict::Renew);
    clock.advance(secs(1));
    assert!(matches!(f.check(&clock), FenceVerdict::Excluded(FenceReason::Stale { elapsed_secs: 91 })));
    // Un petit écart (55 s) entre les horloges, sous le seuil, ne suffit pas.
    f.mark(&clock);
    clock.advance(secs(10));
    clock.advance_wall(secs(55));
    assert_eq!(f.check(&clock), FenceVerdict::Renew);
}

#[test]
fn apres_la_ronde_un_autre_bail_ou_une_version_plus_recente_arrete_l_hote() {
    let st = group(&[1, 2, 3]);
    let tip = pt(0, 5);
    let none =
        ProbeRound { answers: vec![online(2, pt(0, 5)), online(3, pt(0, 4))], unreachable: vec![], elapsed: secs(1) };
    assert_eq!(fence_action(&[], &none, tip), FenceAction::Resume);
    // Personne n'a répondu : rien ne contredit, l'hôte reprend (nouveau lease_id côté application).
    assert_eq!(fence_action(&[], &ProbeRound::default(), tip), FenceAction::Resume);
    // Un autre bail valide : arrêt, session publiée comme branche sans bail.
    assert_eq!(fence_action(&[lease(&st, 2, None)], &none, tip), FenceAction::StopAndFork);
    // Une version plus récente chez un membre (même époque ou époque suivante).
    let newer = ProbeRound { answers: vec![online(2, pt(0, 6))], ..Default::default() };
    assert_eq!(fence_action(&[], &newer, tip), FenceAction::StopAndFork);
    let epoch = ProbeRound { answers: vec![online(2, pt(1, 1))], ..Default::default() };
    assert_eq!(fence_action(&[], &epoch, tip), FenceAction::StopAndFork);
    // Sans pointe de partie (premier hébergement), toute version d'un membre est plus récente.
    assert_eq!(fence_action(&[], &none, None), FenceAction::StopAndFork);
}

#[test]
fn decide_recoit_la_ronde_complete() {
    let st = group(&[1, 2, 3]);
    let g = VersionGraph::new();
    let t = LeaseTable::new();
    let t0 = Instant::now();
    // Personne n'a répondu, des membres sont injoignables : bloqué, pas Héberger sur la foi d'un cache.
    let round = ProbeRound { answers: vec![], unreachable: vec![pk(2), pk(3), pk(9)], elapsed: secs(4) };
    assert_eq!(decide_from(&st, &g, &t, &pk(1), &round, false, t0), Decision::Blocked);
    // Un membre a répondu : héberger est possible (les injoignables sont transmis à la décision).
    let round = ProbeRound { answers: vec![online(2, None)], unreachable: vec![pk(3)], elapsed: secs(4) };
    assert_eq!(decide_from(&st, &g, &t, &pk(1), &round, false, t0), Decision::Host);
}

// --- propriétés ---------------------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn exactly_one_host_keeps_the_lead(bases in prop::collection::vec((0u64..4, 1u8..40), 1..8)) {
        // Un hôte par graine (clés distinctes) : chacun arbitre contre les autres, un seul garde la main.
        let st = group(&[1]);
        let mut seen = std::collections::BTreeSet::new();
        let leases: Vec<Lease> = bases
            .iter()
            .filter(|(_, s)| seen.insert(*s))
            .map(|(n, s)| {
                let mut l = Lease::new(st.id, pk(*s), Some((VersionId([1; 32]), 1)));
                l.phase = if *n % 2 == 0 { LeasePhase::Ready } else { LeasePhase::Starting };
                l
            })
            .collect();
        let keepers = leases
            .iter()
            .filter(|l| arbitrate(l, &leases, &VersionGraph::new()) == Arbitration::Keep)
            .count();
        prop_assert_eq!(keepers, 1);
        // Indépendant de l'ordre des autres.
        let mut rev = leases.clone();
        rev.reverse();
        for l in &leases {
            prop_assert_eq!(arbitrate(l, &leases, &VersionGraph::new()), arbitrate(l, &rev, &VersionGraph::new()));
        }
    }

    #[test]
    fn decide_invariants(
        my in prop::option::of((0u64..3, 1u64..6)),
        online_raw in prop::collection::vec((1u8..6, prop::option::of((0u64..3, 1u64..6))), 0..5),
        lease_holders in prop::collection::vec(1u8..6, 0..3),
        other_source in any::<bool>(),
        solo in any::<bool>(),
    ) {
        let st = group(&[1]);
        let mut i = input(1);
        i.my_latest = my.map(|(e, n)| VersionPoint { epoch: e, number: n });
        // Un membre n'apparaît qu'une fois dans la liste des membres joignables.
        let mut seen = std::collections::BTreeSet::new();
        i.online = online_raw
            .iter()
            .filter(|(s, _)| seen.insert(*s))
            .map(|(s, p)| OnlineMember { key: pk(*s), latest: p.map(|(e, n)| VersionPoint { epoch: e, number: n }) })
            .collect();
        i.leases = lease_holders.iter().map(|s| Lease::new(st.id, pk(*s), None)).collect();
        i.other_source = other_source;
        i.solo = solo;
        let others_online = i.online.iter().any(|m| m.key != pk(1));
        let other_lease = i.leases.iter().any(|l| l.holder != pk(1));
        match decide(&i) {
            Decision::Join(h) => {
                prop_assert!(h != pk(1));
                prop_assert!(other_lease);
            }
            Decision::Sync(f) => {
                prop_assert!(!other_lease);
                let theirs = i.online.iter().find(|m| m.key == f).unwrap().latest;
                prop_assert!(theirs > i.my_latest);
            }
            Decision::Blocked => {
                prop_assert!(!other_lease && !others_online && !other_source && !solo);
            }
            Decision::Host => {
                prop_assert!(!other_lease);
                prop_assert!(others_online || other_source || solo);
            }
            Decision::Unclean { .. } => prop_assert!(false, "aucune partie mal terminée en entrée"),
        }
    }
}
