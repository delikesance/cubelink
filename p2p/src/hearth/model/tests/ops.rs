use super::*;

#[test]
fn create_sets_initial_state() {
    let (ops, st) = chain_start(&[1, 2, 3]);
    assert_eq!(st.creator, pk(1));
    assert_eq!(st.members.len(), 3);
    assert_eq!(st.governance, Governance::Creator);
    assert_eq!((st.epoch, st.op_seq, st.base_version), (0, 1, None));
    assert_eq!(replay(&ops).unwrap(), st);
    assert_eq!(st.head, ops[0].hash());
}

#[test]
fn create_rejects_bad_inputs() {
    let c = key(1);
    let none = BTreeSet::new();
    assert_eq!(SignedOp::create(&c, GroupId([1; 16]), "  ", pack(), &none).unwrap_err(), ModelError::InvalidName);
    let long = "x".repeat(65);
    assert_eq!(SignedOp::create(&c, GroupId([1; 16]), &long, pack(), &none).unwrap_err(), ModelError::InvalidName);
    assert!(SignedOp::create(&c, GroupId([1; 16]), &"é".repeat(64), pack(), &none).is_ok());
    assert_eq!(SignedOp::create(&c, GroupId([1; 16]), "a\nb", pack(), &none).unwrap_err(), ModelError::InvalidName);
    let mut bad = pack();
    bad.manifest_hash = "XYZ".into();
    assert!(matches!(SignedOp::create(&c, GroupId([1; 16]), "ok", bad, &none), Err(ModelError::InvalidPack(_))));
    let mut bad = pack();
    bad.loader.version.clear();
    assert!(matches!(SignedOp::create(&c, GroupId([1; 16]), "ok", bad, &none), Err(ModelError::InvalidPack(_))));
    // 64 membres : le créateur plus 63 autres passe, 64 autres non.
    let many = |n: u8| (10..10 + n).map(pk).collect::<BTreeSet<_>>();
    assert!(SignedOp::create(&c, GroupId([1; 16]), "ok", pack(), &many(63)).is_ok());
    assert_eq!(
        SignedOp::create(&c, GroupId([1; 16]), "ok", pack(), &many(64)).unwrap_err(),
        ModelError::TooManyMembers
    );
}

#[test]
fn create_member_list_includes_creator_even_if_listed() {
    let c = key(1);
    let mut others = BTreeSet::new();
    others.insert(pk(1));
    others.insert(pk(2));
    let op = SignedOp::create(&c, GroupId([1; 16]), "g", pack(), &others).unwrap();
    assert_eq!(GroupState::from_create(&op).unwrap().members.len(), 2);
}

#[test]
fn replay_rejects_forged_create() {
    let (mut ops, _) = chain_start(&[1, 2]);
    // Signature d'une autre clé que celle déclarée.
    let other = key(9);
    ops[0].sigs[0].1 = ops[0].sign_with(&other);
    assert_eq!(replay(&ops).unwrap_err(), ModelError::BadSignature);
    // Nom modifié après signature.
    let (mut ops, _) = chain_start(&[1, 2]);
    if let GroupOp::Create { name, .. } = &mut ops[0].op {
        *name = "Autre".into();
    }
    assert_eq!(replay(&ops).unwrap_err(), ModelError::BadSignature);
    assert_eq!(replay(&[]).unwrap_err(), ModelError::EmptyChain);
}

#[test]
fn creator_governance_requires_creator() {
    let (mut ops, mut st) = chain_start(&[1, 2, 3]);
    // Un simple membre ne peut pas ajouter quelqu'un.
    let err = st.sign_single(GroupOp::AddMember { key: pk(4) }, &key(2)).unwrap_err();
    assert!(matches!(err, ModelError::NotAuthorized { .. }));
    let add = st.sign_single(GroupOp::AddMember { key: pk(4) }, &key(1)).unwrap();
    push(&mut ops, &mut st, add);
    assert!(st.is_member(&pk(4)));
    assert_eq!(st.op_seq, 2);
    assert_eq!(replay(&ops).unwrap(), st);
    // Doublon, retrait du créateur.
    assert_eq!(st.validate_op(&GroupOp::AddMember { key: pk(4) }), Err(ModelError::AlreadyMember));
    assert_eq!(st.validate_op(&GroupOp::RemoveMember { key: pk(1) }), Err(ModelError::CannotRemoveCreator));
    assert_eq!(st.validate_op(&GroupOp::RemoveMember { key: pk(9) }), Err(ModelError::NotMember));
    let rm = st.sign_single(GroupOp::RemoveMember { key: pk(3) }, &key(1)).unwrap();
    push(&mut ops, &mut st, rm);
    assert!(!st.is_member(&pk(3)));
    assert_eq!(replay(&ops).unwrap(), st);
}

#[test]
fn majority_threshold_is_strict() {
    let (mut ops, mut st) = chain_start(&[1, 2, 3, 4]);
    // Le créateur part : gouvernance à la majorité.
    let leave = st.sign_single(GroupOp::Leave, &key(1)).unwrap();
    push(&mut ops, &mut st, leave);
    assert_eq!(st.governance, Governance::Majority);
    assert_eq!(st.members.len(), 3);
    let op = GroupOp::AddMember { key: pk(5) };
    assert_eq!(st.votes_needed(&op), 2);
    let mut p = Proposal::new(&st, op).unwrap();
    assert!(p.vote(&st, &key(2)).unwrap());
    assert!(!p.is_ready(&st));
    assert_eq!(p.approvals(&st), (1, 2));
    assert!(!p.vote(&st, &key(2)).unwrap(), "vote en double ignoré");
    assert_eq!(p.sigs.len(), 1);
    assert!(matches!(p.clone().into_signed(&st), Err(ModelError::NotAuthorized { have: 1, need: 2 })));
    p.vote(&st, &key(3)).unwrap();
    assert!(p.is_ready(&st));
    let signed = p.into_signed(&st).unwrap();
    push(&mut ops, &mut st, signed);
    assert!(st.is_member(&pk(5)));
    assert_eq!(replay(&ops).unwrap(), st);
    // 4 membres : il faut 3 voix.
    assert_eq!(st.votes_needed(&GroupOp::PackUpdate { pack: pack() }), 3);
}

#[test]
fn proposal_rejects_outsiders_and_forged_votes() {
    let (_, st) = chain_start(&[1, 2, 3]);
    let mut p = Proposal::new(&st, GroupOp::AddMember { key: pk(4) }).unwrap();
    assert_eq!(p.vote(&st, &key(9)).unwrap_err(), ModelError::NotMember);
    let good = p.sign(&key(2));
    assert_eq!(p.add_vote(&st, pk(3), good).unwrap_err(), ModelError::BadSignature);
    let mut flipped = good;
    flipped.0[0] ^= 1;
    assert_eq!(p.add_vote(&st, pk(2), flipped).unwrap_err(), ModelError::BadSignature);
    assert_eq!(p.sigs.len(), 0);
    assert!(p.add_vote(&st, pk(2), good).unwrap());
    p.validate(&st).unwrap();
    // Vote sur un invalide (clé qui n'est pas une clé ed25519 valide).
    assert_eq!(p.add_vote(&st, [0xff; 32], good).unwrap_err(), ModelError::NotMember);
}

#[test]
fn proposal_becomes_stale_when_chain_advances() {
    let (_, mut st) = chain_start(&[1, 2, 3]);
    let mut p = Proposal::new(&st, GroupOp::AddMember { key: pk(4) }).unwrap();
    p.vote(&st, &key(1)).unwrap();
    let other = st.sign_single(GroupOp::AddMember { key: pk(5) }, &key(1)).unwrap();
    st.apply(&other).unwrap();
    assert!(!p.is_ready(&st));
    assert_eq!(p.validate(&st).unwrap_err(), ModelError::StaleProposal);
    assert_eq!(p.vote(&st, &key(2)).unwrap_err(), ModelError::StaleProposal);
}

#[test]
fn proposal_validate_rejects_forged_signature_list() {
    let (_, st) = chain_start(&[1, 2, 3]);
    let mut p = Proposal::new(&st, GroupOp::AddMember { key: pk(4) }).unwrap();
    p.vote(&st, &key(1)).unwrap();
    let mut forged = p.clone();
    forged.sigs.push((pk(2), Sig([1; 64])));
    assert_eq!(forged.validate(&st).unwrap_err(), ModelError::BadSignature);
    let mut dup = p.clone();
    dup.sigs.push(dup.sigs[0]);
    assert_eq!(dup.validate(&st).unwrap_err(), ModelError::DuplicateSigner);
    let mut stranger = p.clone();
    let s = stranger.sign(&key(9));
    stranger.sigs.push((pk(9), s));
    assert_eq!(stranger.validate(&st).unwrap_err(), ModelError::NotMember);
    p.validate(&st).unwrap();
}

#[test]
fn continue_without_bumps_epoch_and_keeps_creator_governance() {
    let (mut ops, mut st) = chain_start(&[1, 2, 3, 4]);
    let op = cw(pk(1), vid(5));
    assert_eq!(st.votes_needed(&op), 2, "majorité stricte de 3 membres hors absent");
    let mut p = Proposal::new(&st, op).unwrap();
    // L'absent ne peut pas voter.
    assert_eq!(p.vote(&st, &key(1)).unwrap_err(), ModelError::AbsentCannotVote);
    p.vote(&st, &key(2)).unwrap();
    assert!(!p.is_ready(&st));
    p.vote(&st, &key(3)).unwrap();
    assert!(p.is_ready(&st));
    let signed = p.into_signed(&st).unwrap();
    push(&mut ops, &mut st, signed);
    assert_eq!(st.epoch, 1);
    assert_eq!(st.base_version, Some(vid(5)));
    assert_eq!(st.base_for_epoch(1), Some(vid(5)));
    assert_eq!(st.base_for_epoch(0), None);
    assert_eq!(st.base_for_epoch(2), None);
    assert_eq!(st.governance, Governance::Creator, "la gouvernance ne bascule pas avec l'époque");
    assert!(st.is_member(&pk(1)), "l'absent reste membre");
    assert_eq!(st.continuations.len(), 1);
    assert_eq!(st.continuations[0].at, T0 + MIN_ABSENCE_SECS);
    assert_eq!(replay(&ops).unwrap(), st);
}

#[test]
fn deux_membres_ne_prennent_pas_le_pouvoir_en_ecartant_le_createur() {
    // C (créateur) est écarté par A et B : plus d'époque pour lui, mais aucun pouvoir de plus pour eux.
    let (mut ops, mut st) = chain_start(&[1, 2, 3]);
    run(&mut ops, &mut st, cw(pk(1), vid(5)), &[2, 3]).unwrap();
    assert_eq!((st.epoch, st.governance), (1, Governance::Creator));
    // Retirer le créateur, inviter, changer le modpack : toujours réservé au créateur.
    assert_eq!(
        run(&mut ops, &mut st, GroupOp::RemoveMember { key: pk(1) }, &[2, 3]).unwrap_err(),
        ModelError::CannotRemoveCreator
    );
    assert!(matches!(
        run(&mut ops, &mut st, GroupOp::AddMember { key: pk(9) }, &[2, 3]),
        Err(ModelError::NotAuthorized { .. })
    ));
    // Passer à la majorité : refusé avant 30 jours après la décision, accepté ensuite.
    let early = GroupOp::SetGovernance { at: T0 + MIN_ABSENCE_SECS + DORMANCY_SECS - 1 };
    assert_eq!(run(&mut ops, &mut st, early, &[2, 3]).unwrap_err(), ModelError::CreatorNotDormant);
    let late = GroupOp::SetGovernance { at: T0 + MIN_ABSENCE_SECS + DORMANCY_SECS };
    // Une seule voix sur deux autres membres ne suffit pas.
    assert!(matches!(run(&mut ops, &mut st, late.clone(), &[2]), Err(ModelError::NotAuthorized { .. })));
    run(&mut ops, &mut st, late, &[2, 3]).unwrap();
    assert_eq!(st.governance, Governance::Majority);
    run(&mut ops, &mut st, GroupOp::RemoveMember { key: pk(1) }, &[2, 3]).unwrap();
    assert!(!st.is_member(&pk(1)));
    assert_eq!(replay(&ops).unwrap(), st);
    // Déjà à la majorité : plus de bascule.
    assert_eq!(st.validate_op(&GroupOp::SetGovernance { at: T0 }).unwrap_err(), ModelError::AlreadyMajority);
}

#[test]
fn le_createur_cede_seul_et_une_absence_trop_courte_est_refusee() {
    let (mut ops, mut st) = chain_start(&[1, 2, 3]);
    // Moins de 7 jours sans signe de vie : refusé dès la validation, signé ou non.
    let short = GroupOp::ContinueWithout {
        absent: pk(3),
        base_version: vid(1),
        absent_since: T0,
        at: T0 + MIN_ABSENCE_SECS - 1,
    };
    assert_eq!(st.validate_op(&short).unwrap_err(), ModelError::AbsenceTooShort);
    assert_eq!(Proposal::new(&st, short).unwrap_err(), ModelError::AbsenceTooShort);
    // Un horodatage qui déborde ne contourne pas la règle.
    let overflow = GroupOp::ContinueWithout { absent: pk(3), base_version: vid(1), absent_since: u64::MAX, at: 5 };
    assert_eq!(st.validate_op(&overflow).unwrap_err(), ModelError::AbsenceTooShort);
    // Le créateur passe en majorité de lui-même, à tout moment, mais seul.
    let mut p = Proposal::new(&st, GroupOp::SetGovernance { at: 0 }).unwrap();
    p.vote(&st, &key(1)).unwrap();
    p.vote(&st, &key(2)).unwrap();
    assert!(matches!(p.clone().into_signed(&st), Err(ModelError::NotAuthorized { .. })));
    run(&mut ops, &mut st, GroupOp::SetGovernance { at: 0 }, &[1]).unwrap();
    assert_eq!(st.governance, Governance::Majority);
}

#[test]
fn continue_without_noncreator_keeps_governance_and_creator_may_vote() {
    let (_, st) = chain_start(&[1, 2, 3]);
    let op = cw(pk(3), vid(1));
    let mut p = Proposal::new(&st, op).unwrap();
    p.vote(&st, &key(1)).unwrap(); // 2 membres hors absent : il faut 2 voix
    assert!(!p.is_ready(&st));
    p.vote(&st, &key(2)).unwrap();
    let signed = p.into_signed(&st).unwrap();
    let mut st2 = st.clone();
    st2.apply(&signed).unwrap();
    assert_eq!(st2.governance, Governance::Creator);
    assert_eq!(st2.epoch, 1);
    // Absent inconnu ou groupe d'un seul membre.
    assert_eq!(st.validate_op(&cw(pk(9), vid(1))), Err(ModelError::NotMember));
    let solo = group(&[1]);
    assert_eq!(solo.validate_op(&cw(pk(1), vid(1))), Err(ModelError::NeedsTwoMembers));
}

#[test]
fn leave_rules() {
    let (_, st) = chain_start(&[1, 2]);
    // Un tiers ne peut pas faire partir quelqu'un d'autre : le signataire est celui qui part.
    let signed = st.sign_single(GroupOp::Leave, &key(2)).unwrap();
    let mut st2 = st.clone();
    st2.apply(&signed).unwrap();
    assert_eq!(st2.members.len(), 1);
    assert!(!st2.is_member(&pk(2)));
    // Le dernier ne peut pas partir.
    assert_eq!(st2.validate_op(&GroupOp::Leave), Err(ModelError::LastMember));
    // Deux signataires sur un Leave : refusé.
    let mut p = Proposal::new(&st, GroupOp::Leave).unwrap();
    p.vote(&st, &key(1)).unwrap();
    p.vote(&st, &key(2)).unwrap();
    assert!(matches!(p.into_signed(&st), Err(ModelError::NotAuthorized { .. })));
    // Un non-membre ne peut pas signer un Leave.
    assert_eq!(st.sign_single(GroupOp::Leave, &key(9)).unwrap_err(), ModelError::NotMember);
}

#[test]
fn pack_update_requires_change_and_valid_pack() {
    let (_, st) = chain_start(&[1, 2]);
    assert_eq!(st.validate_op(&GroupOp::PackUpdate { pack: pack() }), Err(ModelError::PackUnchanged));
    let mut np = pack();
    np.manifest_hash = "cd".repeat(32);
    let signed = st.sign_single(GroupOp::PackUpdate { pack: np.clone() }, &key(1)).unwrap();
    let mut st2 = st.clone();
    st2.apply(&signed).unwrap();
    assert_eq!(st2.pack, np);
    np.minecraft = String::new();
    assert!(matches!(st.validate_op(&GroupOp::PackUpdate { pack: np }), Err(ModelError::InvalidPack(_))));
}

#[test]
fn member_cap_enforced_on_add() {
    let seeds: Vec<u8> = (1..=64).collect();
    let st = group(&seeds);
    assert_eq!(st.members.len(), 64);
    assert_eq!(st.validate_op(&GroupOp::AddMember { key: pk(200) }), Err(ModelError::TooManyMembers));
}
