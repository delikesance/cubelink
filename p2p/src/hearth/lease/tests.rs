use super::super::model::testutil::{group, key};
use super::super::model::HearthSigner;
use super::super::version::{SignedVersion, VersionHeader, VersionKind};
use super::*;
use proptest::prelude::*;

fn pk(seed: u8) -> PeerKey {
    key(seed).peer_key()
}

fn lease(st: &GroupState, holder: u8, base: Option<(u8, u64)>) -> Lease {
    Lease::new(st.id, pk(holder), base.map(|(b, n)| (VersionId([b; 32]), n))).signed(&key(holder))
}

/// Le bail suivant de la même partie, signé de nouveau par son titulaire.
fn next(l: &Lease, holder: u8) -> Lease {
    l.renewed().signed(&key(holder))
}

fn obs(t: &mut LeaseTable, st: &GroupState, from: &PeerKey, l: Lease, now: Instant) -> Result<Observed, LeaseError> {
    t.observe(st, &VersionGraph::new(), from, l, now)
}

/// Une chaîne de `n` versions (numéros 1 à n) signées par le membre 2.
fn chain(st: &GroupState, n: u64) -> (VersionGraph, Vec<VersionId>) {
    let mut g = VersionGraph::new();
    let mut ids: Vec<VersionId> = Vec::new();
    for number in 1..=n {
        let h = VersionHeader {
            group_id: st.id,
            number,
            parent: ids.last().copied(),
            epoch: 0,
            author: pk(2),
            pack_hash: "ab".repeat(32),
            created_at: number,
            played_secs: 0,
            kind: VersionKind::Checkpoint,
            collection: [number as u8; 32],
            total_size: 1,
        };
        let v = SignedVersion::sign(&key(2), h).unwrap();
        ids.push(v.id());
        g.insert(st, v).unwrap();
    }
    (g, ids)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn input(me: u8) -> DecideInput {
    DecideInput {
        me: pk(me),
        my_latest: None,
        leases: vec![],
        unclean: vec![],
        online: vec![],
        unreachable: vec![],
        other_source: false,
        solo: false,
    }
}

fn pt(epoch: u64, number: u64) -> Option<VersionPoint> {
    Some(VersionPoint { epoch, number })
}

fn online(seed: u8, latest: Option<VersionPoint>) -> OnlineMember {
    OnlineMember { key: pk(seed), latest }
}

#[test]
fn lease_validation() {
    let st = group(&[1, 2, 3]);
    assert!(lease(&st, 2, None).validate(&st).is_ok());
    assert!(lease(&st, 2, Some((5, 4))).validate(&st).is_ok());
    assert_eq!(lease(&st, 9, None).validate(&st), Err(LeaseError::NotMember));
    let mut l = lease(&st, 2, None);
    l.group_id = GroupId([9; 16]);
    assert_eq!(l.validate(&st), Err(LeaseError::WrongGroup));
    let mut l = lease(&st, 2, None);
    l.ttl_secs = 0;
    assert_eq!(l.validate(&st), Err(LeaseError::BadTtl));
    l.ttl_secs = MAX_LEASE_TTL_SECS + 1;
    assert_eq!(l.validate(&st), Err(LeaseError::BadTtl));
    l.ttl_secs = MAX_LEASE_TTL_SECS;
    assert!(l.validate(&st).is_ok());
    // Base sans numéro, numéro sans base.
    let mut l = lease(&st, 2, Some((5, 4)));
    l.base_number = 0;
    assert_eq!(l.validate(&st), Err(LeaseError::BadBase));
    let mut l = lease(&st, 2, None);
    l.base_number = 3;
    assert_eq!(l.validate(&st), Err(LeaseError::BadBase));
}

#[test]
fn lease_json_roundtrip_and_renewal() {
    let st = group(&[1, 2]);
    let l = lease(&st, 2, Some((7, 3)));
    let json = serde_json::to_string(&l).unwrap();
    assert_eq!(serde_json::from_str::<Lease>(&json).unwrap(), l);
    assert!(serde_json::from_str::<Lease>(&json.replace("\"seq\"", "\"zz\"")).is_err());
    let r = l.renewed();
    assert_eq!((r.seq, r.holder, r.base_number), (2, l.holder, 3));
    assert_eq!(l.ttl_secs, 90);
    assert_eq!(LEASE_RENEW_INTERVAL, secs(30));
    assert_eq!(CONFLICT_WAIT, secs(2));
}

#[test]
fn observe_checks_sender_and_membership() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let now = Instant::now();
    let l = lease(&st, 2, None);
    assert_eq!(obs(&mut t, &st, &pk(3), l.clone(), now), Err(LeaseError::SenderMismatch));
    assert_eq!(obs(&mut t, &st, &pk(9), lease(&st, 9, None), now), Err(LeaseError::NotMember));
    assert!(t.holder(&st.id, now).is_none());
    assert_eq!(obs(&mut t, &st, &pk(2), l, now), Ok(Observed::Accepted));
    assert_eq!(t.holder(&st.id, now).unwrap().holder, pk(2));
}

#[test]
fn lease_expires_relative_to_reception() {
    let st = group(&[1, 2]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    let l1 = lease(&st, 2, None);
    obs(&mut t, &st, &pk(2), l1.clone(), t0).unwrap();
    assert!(t.holder(&st.id, t0 + secs(89)).is_some());
    assert_eq!(t.remaining(&st.id, &pk(2), t0 + secs(60)), Some(secs(30)));
    assert!(t.holder(&st.id, t0 + secs(90)).is_none());
    assert_eq!(t.remaining(&st.id, &pk(2), t0 + secs(90)), None);
    // Un renouvellement reçu à 60 s repousse l'expiration de 90 s à partir de SA réception.
    let l2 = next(&l1, 2);
    assert_eq!(obs(&mut t, &st, &pk(2), l2, t0 + secs(60)), Ok(Observed::Accepted));
    assert!(t.holder(&st.id, t0 + secs(149)).is_some());
    assert!(t.holder(&st.id, t0 + secs(150)).is_none());
}

#[test]
fn seq_rules() {
    let st = group(&[1, 2]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    let mut l = lease(&st, 2, None);
    l.seq = 5;
    let l = l.signed(&key(2));
    obs(&mut t, &st, &pk(2), l.clone(), t0).unwrap();
    // Même seq ou plus ancien, même partie : ignoré, sans prolonger la durée de vie.
    assert_eq!(obs(&mut t, &st, &pk(2), l.clone(), t0 + secs(30)), Ok(Observed::Ignored));
    let mut old = l.clone();
    old.seq = 2;
    let old = old.signed(&key(2));
    assert_eq!(obs(&mut t, &st, &pk(2), old.clone(), t0 + secs(30)), Ok(Observed::Ignored));
    assert!(t.holder(&st.id, t0 + secs(90)).is_none());
    // Même expiré, un seq inférieur ou égal du même lease_id reste ignoré (rejeu)...
    assert_eq!(obs(&mut t, &st, &pk(2), old, t0 + secs(100)), Ok(Observed::Ignored));
    // ... et un seq supérieur est accepté.
    assert_eq!(obs(&mut t, &st, &pk(2), next(&l, 2), t0 + secs(100)), Ok(Observed::Accepted));
    // Un hôte qui redémarre prend un nouveau lease_id : sa seq repart de 1 et il est accepté.
    let restart = lease(&st, 2, None);
    assert_ne!(restart.lease_id, l.lease_id);
    assert_eq!(obs(&mut t, &st, &pk(2), restart.clone(), t0 + secs(110)), Ok(Observed::Accepted));
    assert!(t.holder(&st.id, t0 + secs(111)).is_some());
    // L'ancienne partie est une pierre tombale : son renouvellement est refusé (Superseded).
    assert_eq!(obs(&mut t, &st, &pk(2), next(&next(&l, 2), 2), t0 + secs(120)), Ok(Observed::Superseded));
    assert_eq!(t.tombstone_of(&l.holder, &l.lease_id, t0 + secs(120)), Some(6));
    assert_eq!(t.holder(&st.id, t0 + secs(121)).unwrap().lease_id, restart.lease_id);
}

#[test]
fn release_and_revoke() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    obs(&mut t, &st, &pk(2), lease(&st, 2, None), t0).unwrap();
    assert!(t.release(&st.id, &pk(2)));
    assert!(!t.release(&st.id, &pk(2)));
    assert!(t.holder(&st.id, t0).is_none());
    assert!(t.unclean(&st.id, t0 + secs(500)).is_empty(), "une fin propre n'est pas une partie mal terminée");
    obs(&mut t, &st, &pk(3), lease(&st, 3, None), t0).unwrap();
    assert!(t.revoke(&st.id, &pk(3)));
    assert!(t.active(&st.id, t0).is_empty());
    obs(&mut t, &st, &pk(3), lease(&st, 3, None), t0).unwrap();
    t.forget_group(&st.id);
    assert!(t.active(&st.id, t0).is_empty());
}

#[test]
fn expired_lease_is_unclean_until_resolved() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    obs(&mut t, &st, &pk(2), lease(&st, 2, Some((4, 2))), t0).unwrap();
    assert!(t.unclean(&st.id, t0 + secs(89)).is_empty());
    let u = t.unclean(&st.id, t0 + secs(91));
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].holder, pk(2));
    // Elle reste visible tant que personne ne l'a résolue.
    assert_eq!(t.unclean(&st.id, t0 + secs(100_000)).len(), 1);
    // Un autre membre prend le relais : la partie mal terminée est résolue.
    obs(&mut t, &st, &pk(3), lease(&st, 3, Some((4, 2))), t0 + secs(200)).unwrap();
    assert!(t.unclean(&st.id, t0 + secs(201)).is_empty());
    assert_eq!(t.active(&st.id, t0 + secs(201)).len(), 1);
    // Un LeaseRelease tardif du titulaire efface aussi.
    let mut t2 = LeaseTable::new();
    obs(&mut t2, &st, &pk(2), lease(&st, 2, None), t0).unwrap();
    t2.release(&st.id, &pk(2));
    assert!(t2.unclean(&st.id, t0 + secs(200)).is_empty());
}

#[test]
fn concurrent_leases_order_by_tiebreak() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    obs(&mut t, &st, &pk(3), lease(&st, 3, Some((1, 5))), t0).unwrap();
    obs(&mut t, &st, &pk(2), lease(&st, 2, Some((1, 7))), t0).unwrap();
    obs(&mut t, &st, &pk(1), lease(&st, 1, Some((1, 5))), t0).unwrap();
    let order: Vec<PeerKey> = t.active(&st.id, t0).iter().map(|l| l.holder).collect();
    let mut keys = vec![pk(1), pk(2), pk(3)];
    keys.sort();
    assert_eq!(order, keys, "sans graphe, la plus petite clé d'abord");
    assert_eq!(t.holder(&st.id, t0).unwrap().holder, keys[0]);
}

#[test]
fn un_bail_dont_la_base_contredit_le_graphe_local_est_rejete() {
    let st = group(&[1, 2, 3]);
    let (g, ids) = chain(&st, 3);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    // Numéro déclaré faux pour une base connue : rejeté (on ne gagne pas un départage avec un faux numéro).
    let mut faux = Lease::new(st.id, pk(2), Some((ids[2], 3)));
    faux.base_number = 1;
    let faux = faux.signed(&key(2));
    assert_eq!(t.observe(&st, &g, &pk(2), faux, t0), Err(LeaseError::BadBase));
    assert!(t.active(&st.id, t0).is_empty());
    // Le bon numéro passe ; une base que nous ne connaissons pas encore aussi (elle sera synchronisée).
    assert_eq!(
        t.observe(&st, &g, &pk(2), Lease::new(st.id, pk(2), Some((ids[2], 3))).signed(&key(2)), t0),
        Ok(Observed::Accepted)
    );
    assert_eq!(
        t.observe(&st, &g, &pk(3), Lease::new(st.id, pk(3), Some((VersionId([0xee; 32]), 9))).signed(&key(3)), t0),
        Ok(Observed::Accepted)
    );
}

#[test]
fn un_ttl_au_dela_de_90_secondes_est_refuse() {
    let st = group(&[1, 2]);
    let mut l = lease(&st, 2, None);
    l.ttl_secs = 91;
    assert_eq!(l.validate(&st), Err(LeaseError::BadTtl));
    l.ttl_secs = 90;
    assert!(l.validate(&st).is_ok());
}

#[test]
fn preuve_de_service_ignore_un_titulaire_injoignable_quinze_minutes() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    obs(&mut t, &st, &pk(2), lease(&st, 2, None), t0).unwrap();
    // Un premier échec ne suffit pas.
    assert!(!t.report_unreachable(&st.id, &pk(2), t0 + secs(5)));
    assert!(t.holder(&st.id, t0 + secs(6)).is_some());
    // Le deuxième dans les trois minutes : le bail est ignoré, même renouvelé.
    assert!(t.report_unreachable(&st.id, &pk(2), t0 + secs(60)));
    assert!(t.holder(&st.id, t0 + secs(61)).is_none());
    let l1 = next(&lease(&st, 2, None), 2);
    // (l'ancien lease_id n'est pas connu de la table : la première annonce est acceptée)
    obs(&mut t, &st, &pk(2), l1.clone(), t0 + secs(70)).unwrap();
    assert!(t.holder(&st.id, t0 + secs(71)).is_none());
    assert!(t.unclean(&st.id, t0 + secs(500)).is_empty(), "un titulaire ignoré n'est pas une partie mal terminée");
    // Quinze minutes plus tard, il compte de nouveau.
    obs(&mut t, &st, &pk(2), next(&next(&l1, 2), 2), t0 + secs(60 + 15 * 60)).unwrap();
    assert!(t.holder(&st.id, t0 + secs(61 + 15 * 60)).is_some());
    // Deux échecs espacés de plus de trois minutes ne comptent pas ensemble ; une réussite remet à zéro.
    let mut u = LeaseTable::new();
    obs(&mut u, &st, &pk(3), lease(&st, 3, None), t0).unwrap();
    assert!(!u.report_unreachable(&st.id, &pk(3), t0));
    assert!(!u.report_unreachable(&st.id, &pk(3), t0 + secs(200)));
    u.report_reachable(&st.id, &pk(3));
    assert!(!u.report_unreachable(&st.id, &pk(3), t0 + secs(201)));
}

#[test]
fn une_phase_starting_est_un_bail_et_devient_ready() {
    let st = group(&[1, 2]);
    let s = Lease::starting(st.id, pk(2), None);
    assert_eq!(s.phase, LeasePhase::Starting);
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<Lease>(&json).unwrap(), s);
    // Un ancien message sans phase est un bail prêt.
    let legacy = json.replace(",\"phase\":\"starting\"", "");
    assert_eq!(serde_json::from_str::<Lease>(&legacy).unwrap().phase, LeasePhase::Ready);
    let r = s.renewed();
    assert_eq!((r.phase, r.seq), (LeasePhase::Starting, 2));
    let ready = r.ready();
    assert_eq!((ready.phase, ready.seq), (LeasePhase::Ready, 3));
}

#[test]
fn group_cap() {
    let st = group(&[1, 2]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    for i in 0..MAX_GROUPS {
        t.groups.insert(GroupId([(i % 256) as u8; 16]), HashMap::new());
    }
    // `st.id` = [7; 16] est déjà dans la table (i = 7) : accepté ; un identifiant inédit ne l'est pas.
    assert!(obs(&mut t, &st, &pk(2), lease(&st, 2, None), t0).is_ok());
    let mut t = LeaseTable::new();
    for i in 0..MAX_GROUPS {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&(i as u64 + 1000).to_be_bytes());
        t.groups.insert(GroupId(id), HashMap::new());
    }
    assert_eq!(obs(&mut t, &st, &pk(2), lease(&st, 2, None), t0), Err(LeaseError::TooManyGroups));
}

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

// --- bail signé -----------------------------------------------------------------------------------------

#[test]
fn signature_valide_falsification_et_domaine() {
    let st = group(&[1, 2, 3]);
    let l = lease(&st, 2, Some((5, 4)));
    assert!(l.verify());
    assert_eq!(l.check_received(&st, &pk(2)), Ok(()));
    // Chaque champ est couvert par la signature.
    type Tamper = Box<dyn Fn(&mut Lease)>;
    let tamper: Vec<Tamper> = vec![
        Box::new(|l| l.seq += 1),
        Box::new(|l| l.epoch += 1),
        Box::new(|l| l.lease_id[0] ^= 1),
        Box::new(|l| l.base_number += 1),
        Box::new(|l| l.base_version = None),
        Box::new(|l| l.phase = LeasePhase::Starting),
        Box::new(|l| l.ttl_secs = 30),
        Box::new(|l| l.device_id = pk(3)),
        Box::new(|l| l.group_id = GroupId([1; 16])),
    ];
    for f in tamper {
        let mut m = l.clone();
        f(&mut m);
        assert!(!m.verify(), "un champ modifié doit invalider la signature");
    }
    // Signé par un autre que le titulaire : refusé.
    let forged = Lease::new(st.id, pk(2), None).signed(&key(3));
    assert_eq!(forged.check_received(&st, &pk(2)), Err(LeaseError::BadSignature));
    // Le domaine compte : la même signature sur un autre domaine ne vaut pas bail.
    let mut other = Lease::new(st.id, pk(2), None);
    other.sig = sign_domain(&key(2), b"cubelink/hearth/autre/1", &other.canonical());
    assert!(!other.verify());
    // Émetteur ou appareil différents du titulaire : refusé.
    assert_eq!(l.check_received(&st, &pk(3)), Err(LeaseError::SenderMismatch));
    let mut dev = Lease::new(st.id, pk(2), None);
    dev.device_id = pk(3);
    assert_eq!(dev.signed(&key(2)).check_received(&st, &pk(2)), Err(LeaseError::SenderMismatch));
    // JSON : aller-retour, et un champ en trop est refusé.
    let json = serde_json::to_string(&l).unwrap();
    assert_eq!(serde_json::from_str::<Lease>(&json).unwrap(), l);
    assert!(serde_json::from_str::<Lease>(&json.replace("\"seq\"", "\"zz\"")).is_err());
}

#[test]
fn epoque_et_format_sont_verifies() {
    let st = group(&[1, 2]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    let stale = Lease::new(st.id, pk(2), None).at_epoch(st.epoch + 1).signed(&key(2));
    assert_eq!(obs(&mut t, &st, &pk(2), stale, t0), Err(LeaseError::WrongEpoch));
    let mut bad = Lease::new(st.id, pk(2), None);
    bad.format = 9;
    assert_eq!(obs(&mut t, &st, &pk(2), bad.signed(&key(2)), t0), Err(LeaseError::BadFormat));
    assert!(t.active(&st.id, t0).is_empty());
}

#[test]
fn pierre_tombale_apres_release_dix_minutes() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    let l = lease(&st, 2, None);
    let l3 = next(&next(&l, 2), 2);
    obs(&mut t, &st, &pk(2), l.clone(), t0).unwrap();
    assert!(t.release_lease(&st.id, &pk(2), &l.lease_id, 3, t0 + secs(5)));
    assert!(t.holder(&st.id, t0 + secs(6)).is_none());
    assert_eq!(t.tombstone_of(&pk(2), &l.lease_id, t0 + secs(6)), Some(3));
    // Un Lease tardif de cette partie (seq plus grand compris) est ignoré pendant 10 minutes.
    assert_eq!(obs(&mut t, &st, &pk(2), l3.clone(), t0 + secs(7)), Ok(Observed::Ignored));
    assert_eq!(obs(&mut t, &st, &pk(2), l.clone(), t0 + secs(8)), Ok(Observed::Ignored));
    assert!(t.holder(&st.id, t0 + secs(9)).is_none());
    // Une autre partie du même titulaire n'est pas touchée.
    let autre = lease(&st, 2, None);
    assert_eq!(obs(&mut t, &st, &pk(2), autre.clone(), t0 + secs(10)), Ok(Observed::Accepted));
    // Un release périmé (autre lease_id) ne retire pas la partie en cours.
    assert!(!t.release_lease(&st.id, &pk(2), &l.lease_id, 3, t0 + secs(11)));
    assert!(t.holder(&st.id, t0 + secs(12)).is_some());
    // La pierre tombale tombe au bout de 10 minutes.
    assert_eq!(t.tombstone_of(&pk(2), &l.lease_id, t0 + secs(11 + 600)), None);
    assert_eq!(obs(&mut t, &st, &pk(2), l3, t0 + secs(700)), Ok(Observed::Accepted));
}

#[test]
fn les_pierres_tombales_sont_bornees() {
    let st = group(&[1, 2]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    for i in 0..(MAX_TOMBSTONES + 10) {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&(i as u64).to_be_bytes());
        t.release_lease(&st.id, &pk(2), &id, 1, t0 + Duration::from_millis(i as u64));
    }
    assert!(t.tombstones.len() <= MAX_TOMBSTONES);
}

#[test]
fn une_pierre_tombale_ne_vaut_que_pour_son_titulaire() {
    let st = group(&[1, 2, 3]);
    let mut t = LeaseTable::new();
    let t0 = Instant::now();
    let l = lease(&st, 2, None);
    // Un autre membre enterre le lease_id d'Alice : sans effet sur elle.
    t.release_lease(&st.id, &pk(3), &l.lease_id, 0, t0);
    assert_eq!(obs(&mut t, &st, &pk(2), l.clone(), t0 + secs(1)), Ok(Observed::Accepted));
    assert_eq!(t.tombstone_of(&pk(2), &l.lease_id, t0 + secs(1)), None);
    // Quota par titulaire.
    for i in 0..(MAX_TOMBSTONES_PER_HOLDER + 10) {
        let mut id = [9u8; 16];
        id[..8].copy_from_slice(&(i as u64).to_be_bytes());
        t.release_lease(&st.id, &pk(3), &id, 1, t0 + Duration::from_millis(i as u64));
    }
    assert!(t.tombstones.len() <= MAX_TOMBSTONES_PER_HOLDER);
}

// --- prise en deux phases -------------------------------------------------------------------------------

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

// --- auto-exclusion -------------------------------------------------------------------------------------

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
