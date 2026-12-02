use super::*;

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
