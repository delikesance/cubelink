use super::*;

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
