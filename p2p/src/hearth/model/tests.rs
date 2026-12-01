use super::testutil::*;
use super::*;
use proptest::prelude::*;

fn pk(seed: u8) -> PeerKey {
    key(seed).peer_key()
}

fn chain_start(seeds: &[u8]) -> (Vec<SignedOp>, GroupState) {
    let creator = key(seeds[0]);
    let others: BTreeSet<PeerKey> = seeds[1..].iter().map(|s| pk(*s)).collect();
    let op = SignedOp::create(&creator, GroupId([7; 16]), "Les copains", pack(), &others).unwrap();
    let state = GroupState::from_create(&op).unwrap();
    (vec![op], state)
}

fn push(ops: &mut Vec<SignedOp>, state: &mut GroupState, signed: SignedOp) {
    state.apply(&signed).unwrap();
    ops.push(signed);
}

fn vid(n: u8) -> VersionId {
    VersionId([n; 32])
}

/// Instant de référence des tests (secondes Unix) et `ContinueWithout` décidé 7 jours après le dernier signe de vie.
const T0: u64 = 1_700_000_000;

fn cw(absent: PeerKey, base: VersionId) -> GroupOp {
    GroupOp::ContinueWithout { absent, base_version: base, absent_since: T0, at: T0 + MIN_ABSENCE_SECS }
}

/// Applique `op` signée par les clés `signers` (graines).
fn run(ops: &mut Vec<SignedOp>, st: &mut GroupState, op: GroupOp, signers: &[u8]) -> Result<(), ModelError> {
    let mut p = Proposal::new(st, op)?;
    for s in signers {
        p.vote(st, &key(*s))?;
    }
    let signed = p.into_signed(st)?;
    st.apply(&signed)?;
    ops.push(signed);
    Ok(())
}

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

impl SignedOp {
    fn sign_with(&self, signer: &dyn HearthSigner) -> Sig {
        sign_domain(signer, OP_DOMAIN, &canonical_body(self.op_seq, &self.prev, &self.op))
    }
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

#[test]
fn chain_integrity() {
    let (mut ops, mut st) = chain_start(&[1, 2, 3]);
    let a = st.sign_single(GroupOp::AddMember { key: pk(4) }, &key(1)).unwrap();
    push(&mut ops, &mut st, a);
    let b = st.sign_single(GroupOp::AddMember { key: pk(5) }, &key(1)).unwrap();
    push(&mut ops, &mut st, b);
    // Réordonnée, tronquée au milieu, rejouée.
    let swapped = vec![ops[0].clone(), ops[2].clone(), ops[1].clone()];
    assert!(matches!(replay(&swapped), Err(ModelError::BadSeq { .. })));
    let gap = vec![ops[0].clone(), ops[2].clone()];
    assert!(matches!(replay(&gap), Err(ModelError::BadSeq { expected: 2, got: 3 })));
    let dup = vec![ops[0].clone(), ops[1].clone(), ops[1].clone()];
    assert!(matches!(replay(&dup), Err(ModelError::BadSeq { .. })));
    // Une opération ré-étiquetée avec un autre `prev`.
    let mut bad = ops.clone();
    bad[2].prev = [9; 32];
    assert_eq!(replay(&bad).unwrap_err(), ModelError::BrokenChain);
    // Deuxième `Create`.
    let mut again = ops.clone();
    again[1] = ops[0].clone();
    assert!(replay(&again).is_err());
    // Une chaîne signée valide d'un autre groupe ne se greffe pas.
    let (other_ops, _) = chain_start(&[1, 2, 3]);
    let mut grafted = other_ops;
    grafted.push(ops[1].clone());
    // Même créateur, mêmes paramètres, donc même Create : la greffe est (légitimement) valide ici.
    assert!(replay(&grafted).is_ok());
    let creator = key(1);
    let mut others = BTreeSet::new();
    others.insert(pk(2));
    let c2 = SignedOp::create(&creator, GroupId([8; 16]), "Autre", pack(), &others).unwrap();
    assert_eq!(replay(&[c2, ops[1].clone()]).unwrap_err(), ModelError::BrokenChain);
}

#[test]
fn replay_bounds_chain_length() {
    let (ops, _) = chain_start(&[1]);
    let long = vec![ops[0].clone(); MAX_OPS + 1];
    assert_eq!(replay(&long).unwrap_err(), ModelError::TooManyOps);
}

#[test]
fn canonical_encoding_is_stable() {
    let (ops, _) = chain_start(&[1, 2]);
    let body = canonical_body(ops[0].op_seq, &ops[0].prev, &ops[0].op);
    let text = String::from_utf8(body.clone()).unwrap();
    assert!(text.starts_with(r#"{"op_seq":1,"prev":"0000"#), "{text}");
    assert!(text.contains(r#""op":{"type":"create","id":"07070707070707070707070707070707","name":"Les copains""#));
    assert!(text.contains(r#""loader":{"loader":"neoforge","version":"21.1.77"}"#));
    assert!(!text.contains(' ') || text.contains("Les copains"));
    // Le JSON reçu puis ré-encodé donne le même corps : l'encodage ne dépend pas des octets reçus.
    let json = serde_json::to_string(&ops[0]).unwrap();
    let back: SignedOp = serde_json::from_str(&json).unwrap();
    assert_eq!(back, ops[0]);
    assert_eq!(canonical_body(back.op_seq, &back.prev, &back.op), body);
    assert_eq!(back.hash(), ops[0].hash());
    // Hash = BLAKE3 du corps ; la signature n'y entre pas.
    assert_eq!(ops[0].hash(), *blake3::hash(&body).as_bytes());
    let mut other_sig = ops[0].clone();
    other_sig.sigs[0].1 = Sig([0; 64]);
    assert_eq!(other_sig.hash(), ops[0].hash());
}

#[test]
fn domain_separation_blocks_cross_protocol_signatures() {
    let (ops, _) = chain_start(&[1, 2]);
    let body = canonical_body(1, &GENESIS_PREV, &ops[0].op);
    let wrong = sign_domain(&key(1), b"cubelink/hearth/version/1", &body);
    let mut forged = ops[0].clone();
    forged.sigs[0].1 = wrong;
    assert_eq!(replay(&[forged]).unwrap_err(), ModelError::BadSignature);
    // Signature brute sans domaine : refusée aussi.
    let raw = key(1).sign_raw(&body);
    let mut forged = ops[0].clone();
    forged.sigs[0].1 = raw;
    assert_eq!(replay(&[forged]).unwrap_err(), ModelError::BadSignature);
}

#[test]
fn json_rejects_malformed_input() {
    let (ops, _) = chain_start(&[1, 2]);
    let good = serde_json::to_value(&ops[0]).unwrap();
    // Champ inconnu, clé trop courte, signature trop courte, doublon de membre.
    let mut v = good.clone();
    v["extra"] = serde_json::json!(1);
    assert!(serde_json::from_value::<SignedOp>(v).is_err());
    let mut v = good.clone();
    v["sigs"][0][0] = serde_json::json!("abcd");
    assert!(serde_json::from_value::<SignedOp>(v).is_err());
    let mut v = good.clone();
    v["sigs"][0][1] = serde_json::json!("abcd");
    assert!(serde_json::from_value::<SignedOp>(v).is_err());
    let mut v = good.clone();
    let k = hex::encode(pk(2));
    v["op"]["members"] = serde_json::json!([k.clone(), k]);
    assert!(serde_json::from_value::<SignedOp>(v).is_err());
    let mut v = good.clone();
    v["sigs"] = serde_json::Value::Array((0..65).map(|_| good["sigs"][0].clone()).collect());
    assert!(serde_json::from_value::<SignedOp>(v).is_err());
    let mut v = good;
    v["op"]["members"] = serde_json::Value::Array((0..65u8).map(|i| serde_json::json!(hex::encode([i; 32]))).collect());
    assert!(serde_json::from_value::<SignedOp>(v).is_err());
}

#[test]
fn group_id_hex_roundtrip() {
    let id = GroupId::random();
    assert_eq!(GroupId::from_hex(&id.to_hex()), Some(id));
    assert_eq!(GroupId::from_hex("zz"), None);
    assert_eq!(GroupId::from_hex(&"ab".repeat(15)), None);
    assert_ne!(GroupId::random(), GroupId::random());
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(serde_json::from_str::<GroupId>(&json).unwrap(), id);
}

#[test]
fn identity_signs_ops() {
    let dir = tempfile::tempdir().unwrap();
    let id = Identity::load_or_create(dir.path()).unwrap();
    let op = SignedOp::create(&id, GroupId([3; 16]), "Réel", pack(), &BTreeSet::new()).unwrap();
    let st = replay(&[op]).unwrap();
    assert_eq!(st.creator, id.public_key().to_bytes());
}

// --- propriétés ---------------------------------------------------------------------------------------

/// Construit une chaîne valide à partir d'intentions aléatoires (les intentions impossibles sont ignorées).
fn build_chain(intents: &[(u8, u8, u8)]) -> (Vec<SignedOp>, GroupState) {
    let (mut ops, mut st) = chain_start(&[1, 2, 3]);
    for (n, &(kind, a, b)) in intents.iter().enumerate() {
        let actor = 1 + a % 6;
        let target = 1 + b % 6;
        let op = match kind % 5 {
            0 => GroupOp::AddMember { key: pk(target) },
            1 => GroupOp::RemoveMember { key: pk(target) },
            2 => cw(pk(target), vid(n as u8)),
            3 => {
                let mut p = pack();
                p.manifest_hash = hex::encode([n as u8; 32]);
                GroupOp::PackUpdate { pack: p }
            }
            _ => GroupOp::Leave,
        };
        let Ok(mut prop) = Proposal::new(&st, op.clone()) else { continue };
        let voters: Vec<PeerKey> = if matches!(op, GroupOp::Leave) {
            vec![pk(actor)]
        } else {
            // Créateur d'abord (gouvernance Creator), puis les autres membres.
            let mut v: Vec<PeerKey> = st.members.iter().copied().collect();
            v.sort_by_key(|k| *k != st.creator);
            v
        };
        for k in voters {
            let Some(seed) = (1..=6u8).find(|s| pk(*s) == k) else { continue };
            if prop.is_ready(&st) {
                break;
            }
            let _ = prop.vote(&st, &key(seed));
        }
        if let Ok(signed) = prop.into_signed(&st) {
            st.apply(&signed).unwrap();
            ops.push(signed);
        }
    }
    (ops, st)
}

fn intents() -> impl Strategy<Value = Vec<(u8, u8, u8)>> {
    prop::collection::vec((any::<u8>(), any::<u8>(), any::<u8>()), 0..14)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn replay_matches_incremental_state(it in intents()) {
        let (ops, st) = build_chain(&it);
        prop_assert_eq!(replay(&ops).unwrap(), st);
    }

    #[test]
    fn replay_of_prefix_is_prefix_state(it in intents(), cut in 1usize..16) {
        let (ops, _) = build_chain(&it);
        let cut = cut.min(ops.len());
        let prefix = replay(&ops[..cut]).unwrap();
        prop_assert_eq!(prefix.op_seq as usize, cut);
    }

    #[test]
    fn json_roundtrip_preserves_chain(it in intents()) {
        let (ops, st) = build_chain(&it);
        let json = serde_json::to_string(&ops).unwrap();
        let back: Vec<SignedOp> = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(&back, &ops);
        prop_assert_eq!(replay(&back).unwrap(), st);
    }

    #[test]
    fn forged_signature_is_refused(it in intents(), which in any::<usize>(), byte in 0usize..64, bit in 0u8..8) {
        let (mut ops, _) = build_chain(&it);
        let i = which % ops.len();
        let j = which % ops[i].sigs.len();
        ops[i].sigs[j].1 .0[byte] ^= 1 << bit;
        prop_assert!(replay(&ops).is_err());
    }

    #[test]
    fn signer_swap_is_refused(it in intents(), which in any::<usize>()) {
        let (mut ops, _) = build_chain(&it);
        let i = which % ops.len();
        // Même signature attribuée à une autre clé.
        ops[i].sigs[0].0 = pk(100);
        prop_assert!(replay(&ops).is_err());
    }

    #[test]
    fn dropping_a_signature_is_refused(it in intents(), which in any::<usize>()) {
        // Les chaînes construites n'ont que le nombre exact de signatures : en retirer une brise le seuil.
        let (mut ops, _) = build_chain(&it);
        let i = which % ops.len();
        let j = which % ops[i].sigs.len();
        ops[i].sigs.remove(j);
        prop_assert!(replay(&ops).is_err());
    }

    #[test]
    fn reordering_is_refused(it in intents(), a in any::<usize>(), b in any::<usize>()) {
        let (mut ops, _) = build_chain(&it);
        prop_assume!(ops.len() >= 2);
        let (i, j) = (a % ops.len(), b % ops.len());
        prop_assume!(i != j);
        ops.swap(i, j);
        prop_assert!(replay(&ops).is_err());
    }

    #[test]
    fn removing_a_middle_op_is_refused(it in intents(), a in any::<usize>()) {
        let (mut ops, _) = build_chain(&it);
        prop_assume!(ops.len() >= 3);
        let i = 1 + a % (ops.len() - 2);
        ops.remove(i);
        prop_assert!(replay(&ops).is_err());
    }

    #[test]
    fn members_never_exceed_cap_and_creator_rule_holds(it in intents()) {
        let (_, st) = build_chain(&it);
        prop_assert!(st.members.len() <= MAX_MEMBERS && !st.members.is_empty());
        if st.governance == Governance::Creator {
            prop_assert!(st.members.contains(&st.creator));
        }
    }
}
