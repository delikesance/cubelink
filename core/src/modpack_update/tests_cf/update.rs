use super::*;

#[tokio::test]
async fn update_replaces_adds_and_removes_and_keeps_player_files() {
    let e = env().await;
    let (a1, a2, b, d) =
        (cf_mod(1, "a-1.jar", A1), cf_mod(2, "a-2.jar", A2), cf_mod(3, "b.jar", B1), cf_mod(4, "d.jar", D1));
    mount_mods(&e, &[&a1, &a2, &b, &d]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1, &d], &[("overrides/config/x.toml", CFG1)]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2, &b], &[("overrides/config/x.toml", CFG2)]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("mods/perso.jar"), b"du joueur").unwrap();

    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();

    assert_eq!((r.added, r.removed, r.replaced), (2, 2, 1));
    assert!(r.missing.is_empty(), "{:?}", r.missing);
    assert!(!g.join("mods/a-1.jar").exists(), "le jar renommé ne doit pas rester en double");
    assert_eq!(std::fs::read(g.join("mods/a-2.jar")).unwrap(), A2);
    assert_eq!(std::fs::read(g.join("mods/b.jar")).unwrap(), B1);
    assert!(!g.join("mods/d.jar").exists());
    assert_eq!(std::fs::read(g.join("mods/perso.jar")).unwrap(), b"du joueur");
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), CFG2);
    assert_eq!(e.instances.get(&inst.id).unwrap().pack, Some(origin("2")));
}

#[tokio::test]
async fn update_keeps_a_config_the_player_modified() {
    let e = env().await;
    let a1 = cf_mod(1, "a-1.jar", A1);
    mount_mods(&e, &[&a1]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[("overrides/config/x.toml", CFG1)]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a1], &[("overrides/config/x.toml", CFG2)]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("config/x.toml"), b"volume=11\n").unwrap();

    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();

    assert_eq!(r.kept, vec!["config/x.toml".to_string()]);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"volume=11\n");
}

#[tokio::test]
async fn non_redistributable_mod_is_reported_missing_and_the_rest_is_applied() {
    let e = env().await;
    let (a1, a2) = (cf_mod(1, "a-1.jar", A1), cf_mod(2, "a-2.jar", A2));
    let restricted = CfMod { has_url: false, ..cf_mod(5, "restreint.jar", b"interdit") };
    mount_mods(&e, &[&a1, &a2, &restricted]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2, &restricted], &[]);
    let (inst, g) = install(&e, &v1).await;

    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();

    assert_eq!(r.missing, vec!["mods/restreint.jar".to_string()]);
    assert_eq!(std::fs::read(g.join("mods/a-2.jar")).unwrap(), A2);
    assert!(!g.join("mods/restreint.jar").exists());
    assert_eq!(e.instances.get(&inst.id).unwrap().pack, Some(origin("2")));
}

#[tokio::test]
async fn unknown_fingerprint_jar_on_disk_that_the_new_pack_drops_blocks_the_update() {
    let e = env().await;
    let (a1, a2) = (cf_mod(1, "a-1.jar", A1), cf_mod(2, "a-2.jar", A2));
    let x = CfMod { has_url: false, has_sha1: false, ..cf_mod(6, "x.jar", X1) };
    mount_mods(&e, &[&a1, &a2, &x]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1, &x], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2], &[]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("mods/x.jar"), X1).unwrap();
    let before = std::fs::read_dir(g.join("mods")).unwrap().count();
    // Par `apply` lui-même : la garde est branchée avant tout téléchargement.
    let msg = update(&e, &inst.id, &v1, &v2).await.expect_err("doublon à refuser").to_string();

    assert!(msg.contains("mods/x.jar"), "{msg}");
    assert!(!g.join("mods/a-2.jar").exists());
    assert_eq!(std::fs::read_dir(g.join("mods")).unwrap().count(), before);

    // Le fichier n'est plus sur le disque : plus rien ne bloque.
    std::fs::remove_file(g.join("mods/x.jar")).unwrap();
    guard(&e, &inst, &g, &v1, &v2).await.unwrap();
    update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert_eq!(std::fs::read(g.join("mods/a-2.jar")).unwrap(), A2);
}

/// Ce que `apply` fait avant de planifier : préparation CurseForge puis garde anti-doublon.
async fn guard(e: &Env, inst: &Instance, game_dir: &Path, old: &Path, new: &Path) -> Result<()> {
    let prepared = curseforge::prepare(
        inst,
        None,
        Some(old),
        new,
        &origin("2"),
        &resolver(e),
        &opts(),
        &Arc::new(AtomicBool::new(false)),
    )
    .await?;
    curseforge::refuse_duplicates(&prepared, game_dir)
}

#[tokio::test]
async fn unknown_fingerprint_jar_still_in_the_new_pack_does_not_block() {
    let e = env().await;
    let (a1, a2) = (cf_mod(1, "a-1.jar", A1), cf_mod(2, "a-2.jar", A2));
    let x = CfMod { has_url: false, has_sha1: false, ..cf_mod(6, "x.jar", X1) };
    mount_mods(&e, &[&a1, &a2, &x]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1, &x], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2, &x], &[]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("mods/x.jar"), X1).unwrap();

    guard(&e, &inst, &g, &v1, &v2).await.unwrap();
    update(&e, &inst.id, &v1, &v2).await.unwrap();

    assert_eq!(std::fs::read(g.join("mods/x.jar")).unwrap(), X1);
    assert_eq!(std::fs::read(g.join("mods/a-2.jar")).unwrap(), A2);
}

#[tokio::test]
async fn update_without_key_nor_record_asks_to_reinstall() {
    let e = env().await;
    let a1 = cf_mod(1, "a-1.jar", A1);
    mount_mods(&e, &[&a1]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a1], &[("overrides/config/x.toml", CFG2)]);
    let (inst, _) = install(&e, &v1).await;
    let no_key = CfResolver::with_base_url(e.server.uri());

    let msg = err_text(update_with(&e, &no_key, &inst.id, Some(&v1), &v2).await);

    assert!(msg.contains("réinstalle"), "{msg}");
}

#[tokio::test]
async fn update_refuses_a_new_minecraft_version() {
    let e = env().await;
    let a1 = cf_mod(1, "a-1.jar", A1);
    mount_mods(&e, &[&a1]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[]);
    let v2 = cf_zip(&e, "v2", "1.20.1", &[&a1], &[]);
    let (inst, _) = install(&e, &v1).await;

    let msg = err_text(update(&e, &inst.id, &v1, &v2).await);

    assert!(msg.contains("Minecraft"), "{msg}");
}
