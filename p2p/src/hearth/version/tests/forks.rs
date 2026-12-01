use super::*;

// --- propriétés ---------------------------------------------------------------------------------------

/// Graphe aléatoire : le nœud `i` a pour parent un nœud précédent, ou est une nouvelle racine.
fn build(choices: &[usize]) -> (GroupState, Vec<SignedVersion>) {
    let st = group(&[1, 2, 3]);
    let mut out: Vec<SignedVersion> = Vec::new();
    for (i, c) in choices.iter().enumerate() {
        let pick = c % (i + 1);
        let author = 1 + (i % 3) as u8;
        let (number, parent) = if pick == i { (1, None) } else { (out[pick].header.number + 1, Some(out[pick].id())) };
        out.push(signed(header(&st, author, number, parent, 0, i as u8)));
    }
    (st, out)
}

#[test]
fn une_fourche_resolue_le_reste_apres_une_partie() {
    let st = group(&[1, 2]);
    let mut g = VersionGraph::new();
    let root = ins(&mut g, &st, 1, 1, None, 1);
    // Alice (K) et Bob (D) jouent chacun de leur côté depuis la racine.
    let k = ins(&mut g, &st, 1, 2, Some(root), 10);
    let d = ins(&mut g, &st, 2, 2, Some(root), 20);
    assert_eq!(g.effective_heads(&st).len(), 2, "deux mondes : fourche");
    // Alice garde K : `Restore(K)` posée sur D (même collection que K, numéro plus haut).
    let mut r = header(&st, 1, 3, Some(d), st.epoch, 10);
    r.kind = VersionKind::Restore { from: k };
    let r_id = signed(r).id();
    g.insert(
        &st,
        signed({
            let mut h = header(&st, 1, 3, Some(d), st.epoch, 10);
            h.kind = VersionKind::Restore { from: k };
            h
        }),
    )
    .unwrap();
    let eff: Vec<VersionId> = g.effective_heads(&st).iter().map(|v| v.id()).collect();
    assert_eq!(eff, vec![r_id], "une seule tête juste après la résolution");
    // La partie continue sur la tête effective : la version gardée K reste une tête brute, mais absorbée.
    let s1 = ins(&mut g, &st, 1, 4, Some(r_id), 30);
    assert!(g.heads(&st).iter().any(|v| v.id() == k), "K n'a toujours pas d'enfant");
    let eff: Vec<VersionId> = g.effective_heads(&st).iter().map(|v| v.id()).collect();
    assert_eq!(eff, vec![s1], "plus de fourche après la première partie suivante");
    assert!(!g.is_fork(&st) || g.effective_heads(&st).len() == 1);
}

#[test]
fn une_fourche_a_trois_branches_resolue_reste_resolue() {
    let st = group(&[1, 2, 3]);
    let mut g = VersionGraph::new();
    let root = ins(&mut g, &st, 1, 1, None, 1);
    let a = ins(&mut g, &st, 1, 2, Some(root), 10);
    let b = ins(&mut g, &st, 2, 2, Some(root), 20);
    let c = ins(&mut g, &st, 3, 2, Some(root), 30);
    assert_eq!(g.effective_heads(&st).len(), 3);
    // Garde A : une `Restore` sur B (R1) et une sur C (R2).
    let restore = |g: &mut VersionGraph, parent: VersionId| {
        let mut h = header(&st, 1, 3, Some(parent), st.epoch, 10);
        h.kind = VersionKind::Restore { from: a };
        let v = signed(h);
        let id = v.id();
        g.insert(&st, v).unwrap();
        id
    };
    let r1 = restore(&mut g, b);
    let r2 = restore(&mut g, c);
    assert_eq!(g.effective_heads(&st).len(), 1);
    // Une partie sur la tête effective : ni A, ni la `Restore` restée à côté ne ramènent la fourche.
    let top = g.effective_heads(&st)[0].id();
    assert!(top == r1 || top == r2);
    let s = ins(&mut g, &st, 1, 4, Some(top), 40);
    assert_eq!(g.effective_heads(&st).iter().map(|v| v.id()).collect::<Vec<_>>(), vec![s]);
    // Une vraie nouvelle fourche, elle, reste visible.
    let e = ins(&mut g, &st, 2, 4, Some(top), 50);
    let mut eff: Vec<VersionId> = g.effective_heads(&st).iter().map(|v| v.id()).collect();
    eff.sort();
    let mut want = vec![s, e];
    want.sort();
    assert_eq!(eff, want);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn heads_are_exactly_the_leaves(choices in prop::collection::vec(any::<usize>(), 1..24)) {
        let (st, versions) = build(&choices);
        let mut g = VersionGraph::new();
        for v in &versions {
            prop_assert_eq!(g.insert(&st, v.clone()).unwrap(), Inserted::New);
        }
        let parents: BTreeSet<VersionId> = versions.iter().filter_map(|v| v.header.parent).collect();
        let leaves: BTreeSet<VersionId> = versions.iter().map(|v| v.id()).filter(|id| !parents.contains(id)).collect();
        let heads: BTreeSet<VersionId> = g.heads(&st).iter().map(|v| v.id()).collect();
        prop_assert_eq!(&heads, &leaves);
        prop_assert_eq!(g.is_fork(&st), leaves.len() > 1);
        let max = versions.iter().filter(|v| leaves.contains(&v.id())).map(|v| v.header.number).max().unwrap();
        prop_assert_eq!(g.latest_by_number(&st).unwrap().header.number, max);
        for v in &versions {
            prop_assert_eq!(g.ancestry(&v.id()).len() as u64, v.header.number);
        }
        prop_assert!(g.side_branches(&st).is_empty());
    }

    #[test]
    fn insertion_order_does_not_change_heads(choices in prop::collection::vec(any::<usize>(), 1..24), salt in any::<u64>()) {
        let (st, versions) = build(&choices);
        // Ordre topologique différent : par numéro croissant, puis un ordre pseudo-aléatoire.
        let mut shuffled = versions.clone();
        shuffled.sort_by_key(|v| (v.header.number, (u64::from(v.header.created_at as u32)).wrapping_mul(salt | 1)));
        let mut a = VersionGraph::new();
        for v in &versions { a.insert(&st, v.clone()).unwrap(); }
        let mut b = VersionGraph::new();
        for v in &shuffled { b.insert(&st, v.clone()).unwrap(); }
        let ids = |g: &VersionGraph| g.heads(&st).iter().map(|v| v.id()).collect::<Vec<_>>();
        prop_assert_eq!(ids(&a), ids(&b));
        prop_assert_eq!(a.len(), b.len());
    }

    #[test]
    fn children_before_parents_are_refused(choices in prop::collection::vec(any::<usize>(), 2..16)) {
        let (st, versions) = build(&choices);
        // Le premier nœud avec parent, inséré dans un graphe vide : refusé.
        if let Some(v) = versions.iter().find(|v| v.header.parent.is_some()) {
            let mut g = VersionGraph::new();
            prop_assert!(matches!(g.insert(&st, v.clone()), Err(VersionError::ParentUnknown(_))));
        }
    }
}
