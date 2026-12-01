use super::*;

#[tokio::test]
async fn renamed_non_redistributable_mod_keeps_the_old_version_in_place() {
    let e = env().await;
    let a1 = cf_mod(1, "a-1.jar", A1);
    let r1 = CfMod { project: 900, ..cf_mod(7, "r-1.jar", b"r version 1") };
    let r2 = CfMod { project: 900, has_url: false, ..cf_mod(8, "r-2.jar", b"r version 2") };
    mount_mods(&e, &[&a1, &r1, &r2]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1, &r1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a1, &r2], &[("overrides/config/x.toml", CFG2)]);
    let (inst, g) = install(&e, &v1).await;

    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();

    assert_eq!(r.missing, vec!["mods/r-2.jar".to_string()]);
    // Le joueur garde l'ancienne version tant qu'il n'a pas posé la nouvelle.
    assert_eq!(std::fs::read(g.join("mods/r-1.jar")).unwrap(), b"r version 1");
    assert_eq!(r.removed, 0);
}

#[tokio::test]
async fn undo_removes_a_mod_that_came_without_a_fingerprint() {
    let e = env().await;
    let a1 = CfMod { project: 900, ..cf_mod(1, "a-1.jar", A1) };
    let a2 = CfMod { project: 900, has_sha1: false, ..cf_mod(2, "a-2.jar", A2) };
    mount_mods(&e, &[&a1, &a2]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2], &[]);
    let (inst, g) = install(&e, &v1).await;
    let r = update(&e, &inst.id, &v1, &v2).await.unwrap();
    assert!(g.join("mods/a-2.jar").is_file());

    undo(&e.instances, &inst.id, &r.backup_id, &e.idx).unwrap();

    assert!(!g.join("mods/a-2.jar").exists(), "deux versions du même mod après l'annulation");
    assert_eq!(std::fs::read(g.join("mods/a-1.jar")).unwrap(), A1);
}

#[tokio::test]
async fn disabled_curseforge_mod_stays_disabled_in_its_new_version() {
    let e = env().await;
    let a1 = CfMod { project: 900, ..cf_mod(1, "a-1.jar", A1) };
    let a2 = CfMod { project: 900, ..cf_mod(2, "a-2.jar", A2) };
    mount_mods(&e, &[&a1, &a2]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2], &[]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::rename(g.join("mods/a-1.jar"), g.join("mods/a-1.jar.disabled")).unwrap();

    update(&e, &inst.id, &v1, &v2).await.unwrap();

    assert!(g.join("mods/a-2.jar.disabled").is_file());
    assert!(!g.join("mods/a-2.jar").exists());
}

// ---------- Relecture croisée : mods non résolus, mods non redistribuables posés par le joueur, jar désactivé ----------

/// Installe `v1` puis date le relevé, comme le fait l'app : la mise à jour part du relevé.
async fn install_with_record(e: &Env, v1: &Path) -> (Instance, PathBuf) {
    let (inst, g) = install(e, v1).await;
    record::stamp_origin(&g, &origin("1")).unwrap();
    assert!(!needs_old_pack(&e.instances, &inst.id).unwrap());
    (inst, g)
}

#[tokio::test]
async fn unresolved_new_mod_without_key_keeps_its_old_version_and_is_reported() {
    let e = env().await;
    let r1 = CfMod { project: 900, ..cf_mod(7, "r-1.jar", b"r version 1") };
    let r2 = CfMod { project: 900, has_url: false, ..cf_mod(8, "r-2.jar", b"r version 2") };
    mount_mods(&e, &[&r1, &r2]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&r1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&r2], &[("overrides/config/x.toml", CFG2)]);
    let (inst, g) = install_with_record(&e, &v1).await;
    // Sans clé : r-2 n'est pas redistribuable, la redirection web ne le résout pas.
    let no_key = CfResolver::with_base_url(e.server.uri());

    let r = update_with(&e, &no_key, &inst.id, None, &v2).await.unwrap();

    assert_eq!(std::fs::read(g.join("mods/r-1.jar")).unwrap(), b"r version 1");
    assert_eq!(r.removed, 0);
    assert_eq!(r.missing.len(), 1, "{:?}", r.missing);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), CFG2);
}

#[tokio::test]
async fn non_redistributable_mod_placed_by_the_player_is_updated_without_duplicate() {
    let e = env().await;
    let r1 = CfMod { project: 900, has_url: false, ..cf_mod(7, "r-1.jar", b"r version 1") };
    let r2 = CfMod { project: 900, ..cf_mod(8, "r-2.jar", b"r version 2") };
    mount_mods(&e, &[&r1, &r2]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&r1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&r2], &[]);
    let (inst, g) = install_with_record(&e, &v1).await;
    // Le joueur pose lui-même le jar officiel que l'import n'a pas pu télécharger.
    std::fs::create_dir_all(g.join("mods")).unwrap();
    std::fs::write(g.join("mods/r-1.jar"), b"r version 1").unwrap();

    update_with(&e, &resolver(&e), &inst.id, None, &v2).await.unwrap();

    assert!(!g.join("mods/r-1.jar").exists(), "deux versions du même mod");
    assert_eq!(std::fs::read(g.join("mods/r-2.jar")).unwrap(), b"r version 2");
}

#[tokio::test]
async fn disabled_unknown_fingerprint_jar_on_disk_blocks_the_update() {
    let e = env().await;
    let (a1, a2) = (cf_mod(1, "a-1.jar", A1), cf_mod(2, "a-2.jar", A2));
    let x = CfMod { has_url: false, has_sha1: false, ..cf_mod(6, "x.jar", X1) };
    mount_mods(&e, &[&a1, &a2, &x]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1, &x], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2], &[]);
    let (inst, g) = install(&e, &v1).await;
    std::fs::write(g.join("mods/x.jar.disabled"), X1).unwrap();

    let msg = err_text(update(&e, &inst.id, &v1, &v2).await);

    assert!(msg.contains("mods/x.jar"), "{msg}");
}
