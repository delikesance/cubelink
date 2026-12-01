use super::super::model::testutil::{group, key};
use super::super::model::{GroupOp, Proposal};
use super::*;
use proptest::prelude::*;

fn pk(seed: u8) -> PeerKey {
    key(seed).peer_key()
}

fn header(
    state: &GroupState,
    author: u8,
    number: u64,
    parent: Option<VersionId>,
    epoch: u64,
    tag: u8,
) -> VersionHeader {
    VersionHeader {
        group_id: state.id,
        number,
        parent,
        epoch,
        author: pk(author),
        pack_hash: "ab".repeat(32),
        created_at: 1_700_000_000 + u64::from(tag),
        played_secs: u64::from(tag),
        kind: VersionKind::Session,
        collection: [tag; 32],
        total_size: 1000 + u64::from(tag),
    }
}

fn signed(h: VersionHeader) -> SignedVersion {
    let seed = (1..=10u8).find(|s| pk(*s) == h.author).unwrap();
    SignedVersion::sign(&key(seed), h).unwrap()
}

fn ins(
    g: &mut VersionGraph,
    st: &GroupState,
    author: u8,
    number: u64,
    parent: Option<VersionId>,
    tag: u8,
) -> VersionId {
    let v = signed(header(st, author, number, parent, st.epoch, tag));
    let id = v.id();
    g.insert(st, v).unwrap();
    id
}

fn continued(st: &GroupState, absent: u8, base: VersionId, voters: &[u8]) -> GroupState {
    let mut p = Proposal::new(
        st,
        GroupOp::ContinueWithout {
            absent: pk(absent),
            base_version: base,
            absent_since: 1_000,
            at: 1_000 + crate::hearth::model::MIN_ABSENCE_SECS,
        },
    )
    .unwrap();
    for v in voters {
        p.vote(st, &key(*v)).unwrap();
    }
    let op = p.into_signed(st).unwrap();
    let mut next = st.clone();
    next.apply(&op).unwrap();
    next
}

#[test]
fn id_signature_and_json() {
    let st = group(&[1, 2]);
    let v = signed(header(&st, 1, 1, None, 0, 1));
    assert!(v.verify());
    assert_eq!(v.id(), VersionId(*blake3::hash(&v.header.canonical()).as_bytes()));
    let text = String::from_utf8(v.header.canonical()).unwrap();
    assert!(
        text.starts_with(
            r#"{"group_id":"07070707070707070707070707070707","number":1,"parent":null,"epoch":0,"author":""#
        ),
        "{text}"
    );
    assert!(text.contains(r#""kind":{"kind":"session"}"#), "{text}");
    let json = serde_json::to_string(&v).unwrap();
    let back: SignedVersion = serde_json::from_str(&json).unwrap();
    assert_eq!(back, v);
    assert_eq!(back.id(), v.id());
    // Un autre en-tête, un autre identifiant.
    assert_ne!(signed(header(&st, 1, 1, None, 0, 2)).id(), v.id());
}

#[test]
fn signature_binds_domain_and_author() {
    let st = group(&[1, 2]);
    let v = signed(header(&st, 1, 1, None, 0, 1));
    let mut other_author = v.clone();
    other_author.header.author = pk(2);
    assert!(!other_author.verify());
    let mut tampered = v.clone();
    tampered.header.total_size += 1;
    assert!(!tampered.verify());
    let mut g = VersionGraph::new();
    assert_eq!(g.insert(&st, tampered).unwrap_err(), VersionError::BadSignature);
    // Signature produite avec un autre domaine.
    let wrong = SignedVersion {
        header: v.header.clone(),
        sig: sign_domain(&key(1), b"cubelink/hearth/op/1", &v.header.canonical()),
    };
    assert_eq!(g.insert(&st, wrong).unwrap_err(), VersionError::BadSignature);
    // On ne signe pas au nom d'un autre.
    assert_eq!(SignedVersion::sign(&key(2), v.header.clone()).unwrap_err(), VersionError::BadSignature);
    assert!(g.is_empty());
}

#[test]
fn header_validation() {
    let st = group(&[1, 2]);
    let base = header(&st, 1, 1, None, 0, 1);
    let mut h = base.clone();
    h.number = 2;
    assert!(matches!(h.validate(), Err(VersionError::Invalid(_))), "sans parent, numéro 1 obligatoire");
    let mut h = base.clone();
    h.number = 0;
    assert!(h.validate().is_err());
    let mut h = base.clone();
    h.parent = Some(VersionId([1; 32]));
    assert!(h.validate().is_err(), "avec parent, numéro >= 2");
    let mut h = base.clone();
    h.pack_hash = "zz".into();
    assert!(h.validate().is_err());
    let mut h = base.clone();
    h.total_size = MAX_TOTAL_SIZE + 1;
    assert!(h.validate().is_err());
    let mut h = base.clone();
    h.epoch = 1;
    assert!(h.validate().is_err(), "sans parent, époque 0");
    let mut h = base.clone();
    h.kind = VersionKind::Restore { from: VersionId([5; 32]) };
    assert!(h.validate().is_err(), "restauration sans parent");
    let mut h = header(&st, 1, 2, Some(VersionId([5; 32])), 0, 1);
    h.kind = VersionKind::Restore { from: VersionId([5; 32]) };
    assert!(h.validate().is_err(), "restauration du parent");
    assert!(base.validate().is_ok());
    // JSON : champ inconnu refusé.
    let mut v = serde_json::to_value(signed(base)).unwrap();
    v["header"]["bonus"] = serde_json::json!(1);
    assert!(serde_json::from_value::<SignedVersion>(v).is_err());
}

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

#[test]
fn quota_par_heure_evince_la_plus_ancienne_non_protegee() {
    let st = group(&[1]);
    let mut g = VersionGraph::new();
    let mut parent = None;
    let mut ids = Vec::new();
    // 40 versions (point de reprise tous les 5) à la même heure : le quota de 30/h évince au lieu de refuser.
    for n in 1..=40u64 {
        let mut h = header(&st, 1, n, parent, 0, n as u8);
        h.created_at = 1_000;
        if n % 5 == 0 {
            h.kind = VersionKind::Checkpoint;
        }
        let v = signed(h);
        let id = v.id();
        g.insert(&st, v).unwrap_or_else(|e| panic!("version {n} : {e}"));
        ids.push(id);
        parent = Some(id);
    }
    assert!(g.len() <= MAX_VERSIONS_PER_HOUR + 10, "len {}", g.len());
    let evicted = g.take_evicted();
    assert!(!evicted.is_empty());
    assert!(evicted.contains(&ids[0]), "la plus ancienne part d'abord");
    assert!(!evicted.contains(&ids[39]), "le dernier point de reprise est protégé");
    assert!(evicted.iter().all(|e| !ids[35..].contains(e)), "la queue jusqu'au dernier point de reprise est protégée");
    assert!(!evicted.contains(&ids[39]), "la tête est protégée");
    assert!(g.take_evicted().is_empty());
}

#[test]
fn rechargement_apres_eviction_garde_les_enfants() {
    let st = group(&[1]);
    let mut g = VersionGraph::new();
    let mut parent = None;
    let mut all = Vec::new();
    for n in 1..=40u64 {
        let mut h = header(&st, 1, n, parent, 0, n as u8);
        h.created_at = 1_000;
        if n % 5 == 0 {
            h.kind = VersionKind::Checkpoint;
        }
        let v = signed(h);
        parent = Some(v.id());
        g.insert(&st, v.clone()).unwrap();
        all.push(v);
    }
    let evicted = g.take_evicted();
    assert!(!evicted.is_empty());
    let kept: Vec<_> = all.into_iter().filter(|v| !evicted.contains(&v.id())).collect();
    let mut strict = VersionGraph::new();
    let rejected = kept.iter().filter(|v| strict.insert(&st, (*v).clone()).is_err()).count();
    assert!(rejected > 0, "sans mode permissif, des versions sont rejetées");
    let mut loose = VersionGraph::new();
    loose.set_lenient_parents(true);
    let mut sorted = kept.clone();
    sorted.sort_by_key(|v| v.header.number);
    for v in sorted {
        loose.insert(&st, v).unwrap();
    }
    assert_eq!(loose.len(), kept.len());
}

#[test]
fn quota_sans_version_evincable_refuse() {
    let st = group(&[1]);
    let mut g = VersionGraph::new();
    let mut parent = None;
    // Tout est protégé (pas de point de reprise avant la tête : toute la chaîne remonte à la racine).
    let mut last = Ok(Inserted::New);
    for n in 1..=(MAX_VERSIONS_PER_HOUR as u64 + 1) {
        let mut h = header(&st, 1, n, parent, 0, n as u8);
        h.created_at = 5;
        let v = signed(h);
        parent = Some(v.id());
        last = g.insert(&st, v);
    }
    assert_eq!(last.unwrap_err(), VersionError::TooManyVersions);
}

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
