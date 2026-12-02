use super::*;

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
