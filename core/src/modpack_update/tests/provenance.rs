use super::*;

fn prov(id: &str) -> Provenance {
    Provenance { source: "modrinth".into(), id: id.into() }
}

#[tokio::test]
async fn provenance_follows_the_update_and_the_undo() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    mods::record_provenance(
        &g,
        &[("a.jar".into(), prov("PA")), ("d.jar".into(), prov("PD")), ("b.jar".into(), prov("PB"))],
    )
    .unwrap();
    let before = mods::read_provenance(&g);
    // Les URLs de test ne sont pas celles du CDN : on pose la provenance que l'index en aurait déduite.
    let mut p = prepare(&e.instances.get(&inst.id).unwrap(), &v1, &v2, &origin("v2"), &opts()).unwrap();
    for (k, id) in [("mods/a.jar", "PA"), ("mods/c.jar", "PC")] {
        p.new_state.items.get_mut(k).unwrap().provenance = Some(prov(id));
        let i = p.new_idx.files.iter().position(|f| f.path == k).unwrap();
        p.new_idx.files[i].provenance = Some(prov(id));
    }
    for (k, id) in [("mods/a.jar", "PA"), ("mods/d.jar", "PD")] {
        p.old_state.items.get_mut(k).unwrap().provenance = Some(prov(id));
    }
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
    let now = mods::read_provenance(&g);
    assert_eq!(now.get("a.jar"), Some(&prov("PA")));
    assert_eq!(now.get("c.jar"), Some(&prov("PC")));
    assert_eq!(now.get("b.jar"), Some(&prov("PB")));
    assert!(!now.contains_key("d.jar"), "le mod retiré n'a plus de provenance");
    undo(&e.instances, &inst.id, &r.backup_id, &e.idx).unwrap();
    assert_eq!(mods::read_provenance(&g), before);
}

#[tokio::test]
async fn disabled_mod_stays_disabled_in_its_new_version() {
    let e = env().await;
    // v2 renomme le jar (autre contenu, autre nom) : même projet PA.
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a-1.jar", A1), ("mods/b.jar", B1)], &[]);
    let v2 = pack(&e, "v2", "v2", "0.16.5", &[("mods/a-2.jar", A2), ("mods/b.jar", B1)], &[]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::rename(g.join("mods/a-1.jar"), g.join("mods/a-1.jar.disabled")).unwrap();
    let mut p = prepare(&e.instances.get(&inst.id).unwrap(), &v1, &v2, &origin("v2"), &opts()).unwrap();
    p.old_state.items.get_mut("mods/a-1.jar").unwrap().provenance = Some(prov("PA"));
    p.new_state.items.get_mut("mods/a-2.jar").unwrap().provenance = Some(prov("PA"));
    let i = p.new_idx.files.iter().position(|f| f.path == "mods/a-2.jar").unwrap();
    p.new_idx.files[i].provenance = Some(prov("PA"));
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
    assert_eq!((r.added, r.removed), (1, 1));
    assert!(g.join("mods/a-2.jar.disabled").is_file() && !g.join("mods/a-2.jar").exists());
    assert!(!g.join("mods/a-1.jar.disabled").exists());
    undo(&e.instances, &inst.id, &r.backup_id, &e.idx).unwrap();
    assert!(g.join("mods/a-1.jar.disabled").is_file() && !g.join("mods/a-2.jar.disabled").exists());
}

#[tokio::test]
async fn a_newer_player_version_of_the_same_mod_is_not_duplicated() {
    let e = env().await;
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a-1.jar", A1)], &[]);
    let v2 = pack(&e, "v2", "v2", "0.16.5", &[("mods/a-2.jar", A2)], &[]);
    let (inst, g) = install(&e, &v1).await;
    // Le joueur avait déjà remplacé le jar du pack par sa propre version du même projet.
    std::fs::remove_file(g.join("mods/a-1.jar")).unwrap();
    std::fs::write(g.join("mods/a-joueur.jar"), b"version du joueur").unwrap();
    mods::record_provenance(&g, &[("a-joueur.jar".into(), prov("PA"))]).unwrap();
    let mut p = prepare(&e.instances.get(&inst.id).unwrap(), &v1, &v2, &origin("v2"), &opts()).unwrap();
    p.new_state.items.get_mut("mods/a-2.jar").unwrap().provenance = Some(prov("PA"));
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
    assert_eq!(r.added, 0);
    assert_eq!(r.kept, vec!["mods/a-joueur.jar".to_string()]);
    assert!(!g.join("mods/a-2.jar").exists());
}
