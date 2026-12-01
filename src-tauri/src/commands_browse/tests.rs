use super::mod_fix::FIX_STALE;
use super::pack_update::PackUpdateGuard;
use super::search::valid_version_id;
use super::*;
use crate::state::lock;
use crate::state::test_support::test_state;
use core_lib::browse::BrowseKind;
use core_lib::types::{Loader, LoaderSpec};

fn vanilla() -> LoaderSpec {
    LoaderSpec { loader: Loader::Vanilla, version: String::new() }
}

#[tokio::test]
async fn mods_commands_roundtrip_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let inst = st.instances.create("T", "1.21.1", vanilla(), 2048).unwrap();
    let gd = st.instances.game_dir(&inst.id).unwrap();
    std::fs::create_dir_all(gd.join("mods")).unwrap();
    std::fs::write(gd.join("mods/a.jar"), b"1").unwrap();
    let l = st.mods_list(&inst.id).await.unwrap();
    assert_eq!(l, vec![ModEntry { file: "a.jar".into(), enabled: true, size: 1, custom: false }]);
    st.mods_toggle(&inst.id, "a.jar", false).await.unwrap();
    assert!(!st.mods_list(&inst.id).await.unwrap()[0].enabled);
    assert_eq!(st.instances.get(&inst.id).unwrap().mod_count, 0);

    let src = dir.path().join("mine.jar");
    std::fs::write(&src, b"xyz").unwrap();
    let e = st.mods_add(&inst.id, src.to_str().unwrap()).await.unwrap();
    assert!(e.custom && e.enabled && e.file == "mine.jar");
    assert!(st.mods_list(&inst.id).await.unwrap().iter().any(|m| m.file == "mine.jar" && m.custom));
    assert_eq!(st.instances.get(&inst.id).unwrap().mod_count, 1);
    assert!(st.mods_add(&inst.id, "relatif.jar").await.is_err());

    st.mods_remove(&inst.id, "a.jar.disabled").await.unwrap();
    assert_eq!(st.mods_list(&inst.id).await.unwrap().len(), 1);

    for bad in ["../a.jar", "x/y.jar", "..", ""] {
        assert!(st.mods_toggle(&inst.id, bad, true).await.is_err(), "{bad:?}");
        assert!(st.mods_remove(&inst.id, bad).await.is_err(), "{bad:?}");
    }
    assert!(st.mods_list("../x").await.is_err());
    assert!(st.mods_list("inconnue").await.is_err());

    // Le jeu tourne : modifications refusées.
    *lock(&st.game) = Some(inst.id.clone());
    let e = st.mods_toggle(&inst.id, "mine.jar", false).await.unwrap_err();
    assert!(e.contains("jeu"), "{e}");
    assert!(st.mods_remove(&inst.id, "mine.jar").await.is_err());
}

#[tokio::test]
async fn install_demande_une_instance_pour_un_mod() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let input = BrowseInstallInput {
        source: core_lib::browse::BrowseSource::Modrinth,
        id: "P".into(),
        kind: BrowseKind::Mod,
        version_id: None,
        instance_id: None,
        ram_mb: None,
    };
    let e = st.browse_install(input.clone()).await.unwrap_err();
    assert!(e.contains("instance"), "{e}");
    let e = st.browse_install(BrowseInstallInput { instance_id: Some("../x".into()), ..input }).await.unwrap_err();
    assert!(e.contains("invalide"), "{e}");
}

#[tokio::test]
async fn fix_plan_is_refused_when_mods_change_or_unknown_or_game_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let inst = st.instances.create("T", "1.21.1", vanilla(), 2048).unwrap();
    let gd = st.instances.game_dir(&inst.id).unwrap();
    std::fs::create_dir_all(gd.join("mods")).unwrap();
    std::fs::write(gd.join("mods/a.jar"), b"1").unwrap();
    let plan = st.mods_fix_plan(&inst.id).await.unwrap();
    assert!(plan.plan_id.starts_with("fix-") && plan.actions.is_empty() && plan.unresolved.is_empty());
    // Plan inconnu ou d'une autre instance.
    assert_eq!(st.mods_fix_apply(&inst.id, "fix-nope", vec![]).await.unwrap_err(), FIX_STALE);
    // Le dossier mods change : plan périmé.
    std::fs::write(gd.join("mods/b.jar"), b"22").unwrap();
    assert_eq!(st.mods_fix_apply(&inst.id, &plan.plan_id, vec![]).await.unwrap_err(), FIX_STALE);
    // Plan valable : rien à modifier, pas de sauvegarde.
    let plan = st.mods_fix_plan(&inst.id).await.unwrap();
    let r = st.mods_fix_apply(&inst.id, &plan.plan_id, vec![]).await.unwrap();
    assert!(r.applied.is_empty() && r.backup_id.is_none());
    assert!(st.mods_fix_undo(&inst.id, "../x").await.is_err());
    *lock(&st.game) = Some(inst.id.clone());
    assert!(st.mods_fix_plan(&inst.id).await.unwrap_err().contains("jeu"));
    assert!(st.mods_fix_undo(&inst.id, "123").await.unwrap_err().contains("jeu"));
}

#[tokio::test]
async fn modpack_update_commands_validate_and_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let inst = st.instances.create("T", "1.21.1", vanilla(), 2048).unwrap();
    // Instance inconnue ou identifiant invalide.
    assert!(st.modpack_update_check("../x").await.unwrap_err().contains("invalide"));
    assert!(st.modpack_update_apply("../x", "abc").await.unwrap_err().contains("invalide"));
    assert!(st.modpack_update_undo("../x", "abc").await.unwrap_err().contains("invalide"));
    // Sans origine de modpack : rien à proposer, rien à appliquer.
    assert_eq!(st.modpack_update_check(&inst.id).await.unwrap(), None);
    assert!(st.modpack_update_apply(&inst.id, "abc").await.unwrap_err().contains("origine"));
    // Identifiant de version et de sauvegarde validés.
    st.instances
        .set_pack(
            &inst.id,
            Some(core_lib::types::PackOrigin {
                source: "modrinth".into(),
                project_id: "P".into(),
                version_id: "v1".into(),
            }),
        )
        .unwrap();
    assert!(st.modpack_update_apply(&inst.id, "../x").await.unwrap_err().contains("invalide"));
    assert!(st.modpack_update_apply(&inst.id, "").await.unwrap_err().contains("invalide"));
    // La version déjà installée : rien à faire (double clic, liste pas encore rechargée).
    assert!(st.modpack_update_apply(&inst.id, "v1").await.unwrap_err().contains("déjà installée"));
    assert!(st.modpack_update_undo(&inst.id, "../x").await.is_err());
    // CurseForge : l'identifiant de version ne contient que des chiffres.
    st.instances
        .set_pack(
            &inst.id,
            Some(core_lib::types::PackOrigin {
                source: "curseforge".into(),
                project_id: "100".into(),
                version_id: "1".into(),
            }),
        )
        .unwrap();
    assert!(st.modpack_update_apply(&inst.id, "abc").await.unwrap_err().contains("invalide"));
    assert!(st.modpack_update_apply(&inst.id, "12x").await.unwrap_err().contains("invalide"));
    // Jeu en cours : refus.
    *lock(&st.game) = Some(inst.id.clone());
    assert!(st.modpack_update_apply(&inst.id, "abc").await.unwrap_err().contains("jeu"));
    assert!(st.modpack_update_undo(&inst.id, "123").await.unwrap_err().contains("jeu"));
}

#[test]
fn version_ids_are_validated_per_source() {
    assert!(valid_version_id("modrinth", "modpack-7-v2"));
    assert!(valid_version_id("modrinth", "AANobbMI_x"));
    assert!(!valid_version_id("modrinth", "../x"));
    assert!(!valid_version_id("modrinth", ""));
    assert!(!valid_version_id("modrinth", &"a".repeat(65)));
    assert!(valid_version_id("curseforge", "5002"));
    assert!(!valid_version_id("curseforge", "modpack-7-v2"));
}

#[test]
fn pack_update_guard_allows_one_operation_per_instance() {
    let a = PackUpdateGuard::take("inst-guard-test").unwrap();
    assert!(PackUpdateGuard::take("inst-guard-test").is_err());
    assert!(PackUpdateGuard::take("autre-inst").is_ok());
    drop(a);
    assert!(PackUpdateGuard::take("inst-guard-test").is_ok());
}
