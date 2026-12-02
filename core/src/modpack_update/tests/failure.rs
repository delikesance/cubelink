use super::*;

#[tokio::test]
async fn failure_while_applying_puts_everything_back() {
    let e = env().await;
    let v1 =
        pack(&e, "v1", "v1", "0.16.5", &[("mods/a.jar", A1), ("mods/d.jar", D1)], &[("overrides/config/x.toml", CFG1)]);
    // v2 : a remplacé, d retiré, x.toml changé, et un nouvel override sous `config/sub/` que le joueur bloque avec un FICHIER `config/sub`.
    let v2 = pack(
        &e,
        "v2",
        "v2",
        "0.16.5",
        &[("mods/a.jar", A2)],
        &[("overrides/config/x.toml", CFG2), ("overrides/config/sub/n.toml", b"n")],
    );
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("config/sub"), b"un fichier, pas un dossier").unwrap();
    let (before, refs_before) = (snapshot(&g), refs(&e));
    assert!(update(&e, &inst.id, &v1, &v2).await.is_err());
    assert_eq!(snapshot(&g), before, "l'instance doit être exactement comme avant");
    assert_eq!(e.instances.get(&inst.id).unwrap().pack, Some(origin("v1")));
    assert!(!g.join(BACKUP_DIR).exists() || std::fs::read_dir(g.join(BACKUP_DIR)).unwrap().count() == 0);
    for (sha, n) in &refs_before {
        assert_eq!(refs(&e).get(sha), Some(n));
    }
}

#[tokio::test]
async fn revert_never_deletes_an_original_that_was_not_moved_yet() {
    // Échec pendant les déplacements : le remplacement de a.jar n'a pas commencé, l'original est toujours à sa place.
    let e = env().await;
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a.jar", A1), ("mods/d.jar", D1)], &[]);
    let (inst, g) = install(&e, &v1).await;
    let bdir = g.join(BACKUP_DIR).join("test-backup");
    std::fs::create_dir_all(&bdir).unwrap();
    let digest = Digest { alg: Alg::Sha512, hex: sha512(A2) };
    let mf = Manifest {
        id: "test-backup".into(),
        from: inst.pack.clone(),
        to: origin("v2"),
        loader_from: inst.loader.clone(),
        loader_to: inst.loader.clone(),
        // d.jar déjà déplacé, a.jar pas encore : seul d.jar est dans la sauvegarde.
        moved: vec![
            Moved { rel: "mods/a.jar".into(), provenance: None },
            Moved { rel: "mods/d.jar".into(), provenance: None },
        ],
        added: vec![Added { rel: "mods/a.jar".into(), digest, sha256: None, prov_key: None }],
    };
    std::fs::create_dir_all(bdir.join("files/mods")).unwrap();
    std::fs::rename(g.join("mods/d.jar"), bdir.join("files/mods/d.jar")).unwrap();
    let (errors, _) = revert(&g, &bdir, &mf, &e.idx, true);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A1, "l'original ne doit pas être supprimé");
    assert_eq!(std::fs::read(g.join("mods/d.jar")).unwrap(), D1);
}

#[tokio::test]
async fn unreachable_tolerant_file_is_reported_missing_and_the_rest_is_applied() {
    let e = env().await;
    let (v1, _) = v1v2(&e);
    // Mod CurseForge non redistribuable : introuvable (404), marqué « tolérant » comme à l'import CurseForge.
    let v2 = pack(
        &e,
        "v2cf",
        "v2",
        "0.16.5",
        &[("mods/a.jar", A2), ("mods/b.jar", B1), ("mods/restreint.jar", b"introuvable")],
        &[],
    );
    let (inst, g) = install(&e, &v1).await;
    let mut p = prepare(&e.instances.get(&inst.id).unwrap(), &v1, &v2, &origin("v2"), &opts()).unwrap();
    let i = p.new_idx.files.iter().position(|f| f.path == "mods/restreint.jar").unwrap();
    p.new_idx.files[i].tolerant = true;
    let inst = e.instances.get(&inst.id).unwrap();
    let r = apply_prepared(
        &e.instances,
        &inst,
        p,
        origin("v2"),
        &e.store,
        &e.idx,
        &opts(),
        &None,
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();
    assert_eq!(r.missing, vec!["mods/restreint.jar".to_string()]);
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A2);
    assert!(!g.join("mods/restreint.jar").exists());
    assert_eq!(e.instances.get(&inst.id).unwrap().pack, Some(origin("v2")));
}
