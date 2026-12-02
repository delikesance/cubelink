use super::*;

#[tokio::test]
async fn refuses_minecraft_or_loader_kind_change_and_foreign_project() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    let before = snapshot(&g);
    // Autre projet.
    let other = PackOrigin { source: "modrinth".into(), project_id: "AUTRE".into(), version_id: "v2".into() };
    let r = apply(
        &e.instances,
        &inst.id,
        Some(&v1),
        &v2,
        other,
        &CfResolver::new(),
        &e.store,
        &e.idx,
        &opts(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .await;
    assert!(matches!(r, Err(Error::Invalid(_))));
    // Autre loader (neoforge) : refus.
    let neo = {
        let idx = serde_json::to_vec(&serde_json::json!({"formatVersion": 1, "versionId": "n", "name": "P", "files": [], "dependencies": {"minecraft": "1.21.1", "neoforge": "21.1.1"}})).unwrap();
        let p = e.tmp.path().join("neo.mrpack");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        w.start_file("modrinth.index.json", SimpleFileOptions::default()).unwrap();
        w.write_all(&idx).unwrap();
        w.finish().unwrap();
        p
    };
    let r = update(&e, &inst.id, &v1, &neo).await;
    assert!(matches!(&r, Err(Error::Invalid(m)) if m.contains("loader")), "{r:?}");
    assert_eq!(snapshot(&g), before);
    // Instance sans origine : refus.
    e.instances.set_pack(&inst.id, None).unwrap();
    assert!(matches!(update(&e, &inst.id, &v1, &v2).await, Err(Error::Invalid(_))));
}

#[tokio::test]
async fn loader_version_bump_is_applied_and_undone() {
    let e = env().await;
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a.jar", A1)], &[]);
    let v2 = pack(&e, "v2", "v2", "0.16.9", &[("mods/a.jar", A2)], &[]);
    let (inst, _g) = install(&e, &v1).await;
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!(e.instances.get(&inst.id).unwrap().loader.version, "0.16.9");
    let back = undo(&e.instances, &inst.id, &r.backup_id, &e.idx).unwrap();
    assert_eq!(back.loader.version, "0.16.5");
}

#[tokio::test]
async fn malicious_new_pack_is_refused_before_any_change() {
    let e = env().await;
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a.jar", A1)], &[]);
    let (inst, g) = install(&e, &v1).await;
    let before = snapshot(&g);
    for (name, entry) in [("trav", "overrides/../evil.txt"), ("exe", "overrides/mods/x.exe")] {
        let v2 = pack(&e, name, "v2", "0.16.5", &[("mods/a.jar", A2)], &[(entry, b"x")]);
        assert!(update(&e, &inst.id, &v1, &v2).await.is_err(), "{entry}");
        assert_eq!(snapshot(&g), before);
    }
    // Fichier d'index hors des dossiers autorisés.
    let v2 = pack(&e, "bad", "v2", "0.16.5", &[("../evil.jar", A2)], &[]);
    assert!(update(&e, &inst.id, &v1, &v2).await.is_err());
    assert_eq!(snapshot(&g), before);
}

#[tokio::test]
async fn revert_restores_the_old_state_from_the_manifest_alone() {
    // `revert` (utilisé aussi par la remise en état après un échec) remet l'ancien état depuis le seul manifeste.
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    let bdir = g.join(BACKUP_DIR).join(&r.backup_id);
    // On simule l'état d'un arrêt en plein milieu : un des fichiers sauvegardés est revenu à sa place avant le crash.
    let mf: Manifest = serde_json::from_slice(&std::fs::read(bdir.join("manifest.json")).unwrap()).unwrap();
    let (errors, kept) = revert(&g, &bdir, &mf, &e.idx, true);
    assert!(errors.is_empty() && kept.is_empty(), "{errors:?}");
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A1);
}
