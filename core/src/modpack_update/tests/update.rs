use super::*;

#[tokio::test]
async fn update_adds_replaces_removes_and_keeps_player_files() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    // Le joueur : un mod à lui, des mondes, ses options, un fichier de config modifié (y.toml reste celui du pack).
    std::fs::create_dir_all(g.join("saves/Monde")).unwrap();
    std::fs::write(g.join("saves/Monde/level.dat"), b"monde").unwrap();
    std::fs::write(g.join("options.txt"), b"fov:90").unwrap();
    std::fs::write(g.join("mods/perso.jar"), b"mod du joueur").unwrap();

    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!((r.added, r.removed, r.replaced), (1, 1, 2), "{r:?}"); // c ajouté ; d retiré ; a et x.toml remplacés
    assert!(r.kept.is_empty(), "{:?}", r.kept);
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A2);
    assert_eq!(std::fs::read(g.join("mods/b.jar")).unwrap(), B1);
    assert_eq!(std::fs::read(g.join("mods/c.jar")).unwrap(), C1);
    assert!(!g.join("mods/d.jar").exists());
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), CFG2);
    assert_eq!(std::fs::read(g.join("mods/perso.jar")).unwrap(), b"mod du joueur");
    assert_eq!(std::fs::read(g.join("saves/Monde/level.dat")).unwrap(), b"monde");
    assert_eq!(std::fs::read(g.join("options.txt")).unwrap(), b"fov:90");
    // L'ancien état est sauvegardé.
    let b = g.join(BACKUP_DIR).join(&r.backup_id);
    assert_eq!(std::fs::read(b.join("files/mods/a.jar")).unwrap(), A1);
    assert_eq!(std::fs::read(b.join("files/mods/d.jar")).unwrap(), D1);
    assert_eq!(std::fs::read(b.join("files/config/x.toml")).unwrap(), CFG1);
    assert_eq!(e.instances.get(&inst.id).unwrap().pack, Some(origin("v2")));
}

#[tokio::test]
async fn player_modified_config_is_kept_and_reported() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("config/x.toml"), b"volume=11 (le joueur)\n").unwrap();
    // y.toml : supprimé par le joueur, inchangé dans le pack : on ne le recrée pas.
    std::fs::remove_file(g.join("config/y.toml")).unwrap();
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!(r.kept, vec!["config/x.toml".to_string()]);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"volume=11 (le joueur)\n");
    assert!(!g.join("config/y.toml").exists());
    // Le mod du pack, lui, est bien mis à jour.
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A2);
}

#[tokio::test]
async fn player_modified_pack_mod_is_not_replaced_or_removed() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    // Fichier du pack modifié par le joueur : remplacement et retrait refusés, tout le reste avance.
    std::fs::write(g.join("mods/a.jar"), b"patche par le joueur").unwrap();
    std::fs::write(g.join("mods/d.jar"), b"d aussi").unwrap();
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!(r.kept, vec!["mods/a.jar".to_string(), "mods/d.jar".to_string()]);
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), b"patche par le joueur");
    assert_eq!(std::fs::read(g.join("mods/d.jar")).unwrap(), b"d aussi");
    assert_eq!(std::fs::read(g.join("mods/c.jar")).unwrap(), C1);
}

#[tokio::test]
async fn undo_restores_the_exact_tree_pack_origin_and_store_refs() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("mods/perso.jar"), b"mod du joueur").unwrap();
    std::fs::write(g.join("options.txt"), b"fov:90").unwrap();
    let (before, refs_before) = (snapshot(&g), refs(&e));
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_ne!(snapshot(&g), before);
    let back = undo(&e.instances, &inst.id, &r.backup_id, &e.idx).unwrap();
    assert_eq!(snapshot(&g), before, "l'arbre doit être identique octet pour octet");
    assert_eq!(back.pack, Some(origin("v1")));
    assert!(!g.join(BACKUP_DIR).join(&r.backup_id).exists());
    // Références du magasin : les objets de v2 retombent à leur compte d'avant (zéro ou absents), ceux de v1 reviennent.
    let after = refs(&e);
    for (sha, n) in &refs_before {
        assert_eq!(after.get(sha), Some(n), "références de {sha}");
    }
    for (sha, n) in &after {
        if !refs_before.contains_key(sha) {
            assert_eq!(*n, 0, "objet de la nouvelle version encore référencé : {sha}");
        }
    }
    // Une deuxième annulation ne trouve plus rien.
    assert!(matches!(undo(&e.instances, &inst.id, &r.backup_id, &e.idx), Err(Error::NotFound(_))));
}

#[tokio::test]
async fn undo_keeps_files_the_player_changed_since_the_update() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, g) = install(&e, &v1).await;
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    std::fs::write(g.join("config/x.toml"), b"volume=5 (apres la mise a jour)\n").unwrap();
    undo(&e.instances, &inst.id, &r.backup_id, &e.idx).unwrap();
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"volume=5 (apres la mise a jour)\n");
    // Le reste est revenu.
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A1);
    assert_eq!(std::fs::read(g.join("mods/d.jar")).unwrap(), D1);
    assert!(!g.join("mods/c.jar").exists());
}

#[tokio::test]
async fn undo_refuses_after_a_newer_update_and_bad_ids() {
    let e = env().await;
    let (v1, v2) = v1v2(&e);
    let (inst, _g) = install(&e, &v1).await;
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    e.instances.set_pack(&inst.id, Some(origin("v3"))).unwrap();
    assert!(matches!(undo(&e.instances, &inst.id, &r.backup_id, &e.idx), Err(Error::Invalid(_))));
    for bad in ["../x", "", "a/b", "a b"] {
        assert!(matches!(undo(&e.instances, &inst.id, bad, &e.idx), Err(Error::Invalid(_))), "{bad:?}");
    }
}

#[tokio::test]
async fn failed_download_leaves_the_instance_untouched() {
    let e = env().await;
    let (v1, _) = v1v2(&e);
    // v2 demande un mod que le faux serveur ne sert pas (404) : rien ne doit bouger.
    let v2 = pack(
        &e,
        "v2bad",
        "v2",
        "0.16.5",
        &[("mods/a.jar", A2), ("mods/b.jar", B1), ("mods/zzz.jar", b"introuvable")],
        &[("overrides/config/x.toml", CFG2)],
    );
    let (inst, g) = install(&e, &v1).await;
    let before = snapshot(&g);
    assert!(update(&e, &inst.id, &v1, &v2).await.is_err());
    assert_eq!(snapshot(&g), before);
    assert!(!g.join(BACKUP_DIR).exists() || std::fs::read_dir(g.join(BACKUP_DIR)).unwrap().count() == 0);
    assert_eq!(e.instances.get(&inst.id).unwrap().pack, Some(origin("v1")));
}

#[tokio::test]
async fn saves_and_options_in_the_new_overrides_are_never_written() {
    let e = env().await;
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a.jar", A1)], &[]);
    let v2 = pack(
        &e,
        "v2",
        "v2",
        "0.16.5",
        &[("mods/a.jar", A1)],
        &[
            ("overrides/saves/Monde/level.dat", b"pack"),
            ("overrides/options.txt", b"fov:30"),
            ("overrides/servers.dat", b"s"),
            ("overrides/config/ok.toml", b"ok=1"),
            ("client-overrides/logs/latest.log", b"l"),
        ],
    );
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("options.txt"), b"fov:90").unwrap();
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!(r.added, 1);
    assert_eq!(std::fs::read(g.join("options.txt")).unwrap(), b"fov:90");
    assert!(!g.join("saves").exists() && !g.join("servers.dat").exists() && !g.join("logs").exists());
    assert_eq!(std::fs::read(g.join("config/ok.toml")).unwrap(), b"ok=1");
}

#[tokio::test]
async fn player_file_at_a_new_path_wins() {
    let e = env().await;
    let v1 = pack(&e, "v1", "v1", "0.16.5", &[("mods/a.jar", A1)], &[]);
    let v2 = pack(
        &e,
        "v2",
        "v2",
        "0.16.5",
        &[("mods/a.jar", A1), ("mods/c.jar", C1)],
        &[("overrides/config/n.toml", b"pack")],
    );
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("mods/c.jar"), b"c du joueur").unwrap();
    std::fs::create_dir_all(g.join("config")).unwrap();
    std::fs::write(g.join("config/n.toml"), b"n du joueur").unwrap();
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!((r.added, r.kept.clone()), (0, vec!["config/n.toml".to_string(), "mods/c.jar".to_string()]));
    assert_eq!(std::fs::read(g.join("mods/c.jar")).unwrap(), b"c du joueur");
    assert_eq!(std::fs::read(g.join("config/n.toml")).unwrap(), b"n du joueur");
}
