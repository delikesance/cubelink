use super::*;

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
