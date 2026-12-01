use crate::hearth::model::{testutil, GroupOp, HearthSigner};
use crate::hearth::version::{VersionHeader, VersionKind};

use crate::hearth::lease::{Claim, ClaimConflict, ReleaseReason};
use crate::hearth::model::{GroupId, Sig, SignedOp};
use crate::hearth::store::GroupKey;
use crate::hearth::version::{SignedVersion, VersionId};

use super::handler::{rejected, Served};
use super::paging::{page_ops, page_versions};
use super::unresolved_heads;
use super::{Request, Response, Status, MAX_PAGE_ITEMS, MAX_REASON_CHARS, PAGE_BUDGET};

fn version(n: u64, tag: u8) -> SignedVersion {
    let k = testutil::key(1);
    let header = VersionHeader {
        group_id: GroupId([1; 16]),
        number: n,
        parent: if n == 1 { None } else { Some(VersionId([tag; 32])) },
        epoch: 0,
        author: k.peer_key(),
        pack_hash: "a".repeat(64),
        created_at: 1,
        played_secs: 1,
        kind: VersionKind::Session,
        collection: [tag; 32],
        total_size: 1,
    };
    SignedVersion::sign(&k, header).unwrap()
}

/// Une chaîne de versions numérotées `from..=to` dont la première a pour parent `parent`.
fn chain(from: u64, to: u64, parent: Option<VersionId>, tag: u8) -> Vec<SignedVersion> {
    let k = testutil::key(1);
    let mut out: Vec<SignedVersion> = Vec::new();
    let mut parent = parent;
    for n in from..=to {
        let header = VersionHeader {
            group_id: GroupId([1; 16]),
            number: n,
            parent,
            epoch: 0,
            author: k.peer_key(),
            pack_hash: "a".repeat(64),
            created_at: 1,
            played_secs: 1,
            kind: VersionKind::Session,
            collection: [tag; 32],
            total_size: 1,
        };
        let v = SignedVersion::sign(&k, header).unwrap();
        parent = Some(v.id());
        out.push(v);
    }
    out
}

#[test]
fn unresolved_heads_follow_parents_to_a_known_ancestor() {
    let main = chain(1, 50, None, 1);
    let low = chain(31, 33, Some(main[29].id()), 2); // n° 31 à 33, parent n° 30
    let known: std::collections::HashSet<VersionId> = main.iter().map(SignedVersion::id).collect();
    let known = |id: &VersionId| known.contains(id);
    let (head_main, head_low) = (main[49].id(), low[2].id());
    let wanted = [head_main, head_low];

    // Le lot « après 49 » ne contient pas la branche basse : sa tête reste à résoudre.
    assert_eq!(unresolved_heads(&known, &[], &wanted), vec![head_low]);
    // Le lot complet la contient, et son parent (n° 30) est connu : tout est résolu.
    assert!(unresolved_heads(&known, &low, &wanted).is_empty());
    // Tête présente mais sa lignée est coupée (n° 32 seule, parent n° 31 absent) : non résolue.
    assert_eq!(unresolved_heads(&known, &low[1..], &wanted), vec![head_low]);
    // Rien à chercher.
    assert!(unresolved_heads(&known, &[], &[head_main]).is_empty());
    assert!(unresolved_heads(&known, &[], &[]).is_empty());
}

#[test]
fn unresolved_heads_accept_a_root_chain_in_the_batch() {
    let all = chain(1, 3, None, 1);
    let none = |_: &VersionId| false;
    assert!(unresolved_heads(&none, &all, &[all[2].id()]).is_empty());
    assert_eq!(unresolved_heads(&none, &all[1..], &[all[2].id()]).len(), 1);
}

#[test]
fn messages_roundtrip_in_json() {
    let g = GroupId([7; 16]);
    let reqs = vec![
        Request::Hello {
            group_id: g,
            op_seq: 3,
            heads: vec![VersionId([1; 32])],
            complete_heads: Some(vec![VersionId([2; 32])]),
        },
        Request::Hello { group_id: g, op_seq: 3, heads: vec![VersionId([1; 32])], complete_heads: None },
        Request::GetOps { group_id: g, after: 2 },
        Request::GetVersions { group_id: g, after_number: 0 },
        Request::LeaseRelease {
            group_id: g,
            lease_id: [4; 16],
            last_seq: 7,
            reason: ReleaseReason::Crashed { mod_hint: Some("x".into()) },
            version: None,
        },
        Request::LeaseClaim {
            claim: Claim {
                group_id: g,
                lease_id: [5; 16],
                holder: [1; 32],
                device_id: [1; 32],
                base_version: Some(VersionId([3; 32])),
                base_number: 2,
                epoch: 0,
            },
        },
        Request::Vote { group_id: g, proposal_id: [9; 32], sig: Sig([5; 64]) },
        Request::HaveVersion { group_id: g, version: VersionId([2; 32]) },
        Request::OfferVersion { version: version(2, 4) },
    ];
    for r in reqs {
        let bytes = serde_json::to_vec(&r).unwrap();
        assert_eq!(serde_json::from_slice::<Request>(&bytes).unwrap(), r);
    }
    let conflict = ClaimConflict {
        kind: super::super::lease::ConflictKind::Claim,
        holder: [2; 32],
        lease_id: [6; 16],
        base_version: None,
        base_number: 0,
    };
    for r in [Response::ClaimAck, Response::ClaimConflict { conflict }] {
        assert_eq!(serde_json::from_slice::<Response>(&serde_json::to_vec(&r).unwrap()).unwrap(), r);
    }
    let resp = Response::Status { op_seq: 1, heads: vec![], complete_heads: Some(vec![]), lease: None };
    assert_eq!(serde_json::from_slice::<Response>(&serde_json::to_vec(&resp).unwrap()).unwrap(), resp);
    // Compatibilité : un nœud plus ancien n'envoie pas `complete_heads` (on se rabat sur `heads`), et ignore le champ
    // quand on le lui envoie.
    let old = br#"{"type":"status","op_seq":1,"heads":[],"lease":null}"#;
    let Response::Status { complete_heads, .. } = serde_json::from_slice::<Response>(old).unwrap() else {
        panic!("status attendu")
    };
    assert_eq!(complete_heads, None);
    let st = Status { op_seq: 1, heads: vec![VersionId([1; 32])], complete_heads: None, lease: None };
    assert_eq!(st.announced(), &[VersionId([1; 32])]);
    let st = Status { complete_heads: Some(vec![VersionId([2; 32])]), ..st };
    assert_eq!(st.announced(), &[VersionId([2; 32])]);
    let none =
        serde_json::to_string(&Request::Hello { group_id: g, op_seq: 1, heads: vec![], complete_heads: None }).unwrap();
    assert!(!none.contains("complete_heads"), "un Hello sans version complète garde l'ancien format : {none}");
    // Le type est une étiquette lisible, la clé de groupe ne sort pas en `Debug`.
    let inv = Request::GroupInvite { ops: vec![], total_ops: 0, group_key: GroupKey::random() };
    assert!(!format!("{inv:?}").contains("group_key: GroupKey(["));
    assert_eq!(format!("{:?}", GroupKey::random()), "GroupKey(..)");
}

#[test]
fn unknown_or_malformed_messages_do_not_parse() {
    assert!(serde_json::from_slice::<Request>(b"{\"type\":\"inconnu\"}").is_err());
    assert!(serde_json::from_slice::<Request>(b"{\"type\":\"get_ops\",\"group_id\":\"zz\",\"after\":1}").is_err());
    assert!(serde_json::from_slice::<Request>(
        b"{\"type\":\"get_ops\",\"group_id\":\"00000000000000000000000000000000\",\"after\":-1}"
    )
    .is_err());
    assert!(serde_json::from_slice::<Request>(b"pas du json").is_err());
}

#[test]
fn pages_respect_size_and_keep_forks_together() {
    // Beaucoup de versions : la page est bornée en nombre et en octets, et ne coupe pas un numéro en deux.
    let vs: Vec<SignedVersion> =
        (0..(MAX_PAGE_ITEMS as u64 + 1)).map(|i| version(2 + i / 2, (i % 200) as u8 + 1)).collect();
    let (page, more) = page_versions(vs.clone());
    assert!(more);
    assert!(page.len() <= MAX_PAGE_ITEMS);
    let last = page.last().unwrap().header.number;
    assert!(
        vs.iter().filter(|v| v.header.number == last).count()
            == page.iter().filter(|v| v.header.number == last).count()
    );
    let total: usize = page.iter().map(|v| serde_json::to_vec(v).unwrap().len()).sum();
    assert!(total <= PAGE_BUDGET + 2048);
    // Une petite liste passe entière, sans `more`.
    let (page, more) = page_versions(vec![version(2, 1), version(3, 2)]);
    assert_eq!((page.len(), more), (2, false));
    // Ops : un seul élément est toujours renvoyé, même énorme.
    let k = testutil::key(1);
    let op = SignedOp::create(&k, GroupId([1; 16]), "x", testutil::pack(), &Default::default()).unwrap();
    let (ops, more) = page_ops(vec![op.clone(); 3]);
    assert_eq!((ops.len(), more), (3, false));
    let _ = GroupOp::Leave;
}

#[test]
fn rejection_reasons_are_bounded() {
    let Served::Reply(Response::Rejected { reason }) = rejected("a\nb".repeat(500)) else { panic!() };
    assert!(reason.chars().count() <= MAX_REASON_CHARS);
    assert!(!reason.contains('\n'));
}
