use super::*;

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
