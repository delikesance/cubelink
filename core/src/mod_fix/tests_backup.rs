//! Tests de l'empreinte, des sauvegardes et des plans sur instance réelle.

use super::backup::backup_root;
use super::backup::prune_backups;
use super::backup::write_manifest;
use super::backup::Manifest;
use super::names::loader_str;
use super::tests::{dlo, env, put};
use super::*;
use crate::providers::curseforge_api::CfApi;
use crate::providers::modrinth_api::ModrinthClient;

#[test]
fn fingerprint_changes_with_mods_and_ignores_backups() {
    let e = env();
    put(&e, "a.jar", b"1");
    let f1 = mods_fingerprint(&e.game);
    assert_eq!(f1, mods_fingerprint(&e.game));
    std::fs::create_dir_all(e.game.join("mods").join(BACKUP_DIR).join("x")).unwrap();
    assert_eq!(f1, mods_fingerprint(&e.game));
    put(&e, "b.jar", b"2");
    assert_ne!(f1, mods_fingerprint(&e.game));
}

#[test]
fn keeps_only_five_backups_and_validates_ids() {
    let e = env();
    for i in 0..8 {
        let d = backup_root(&e.game).join(format!("{i:03}"));
        write_manifest(&d, &Manifest { id: format!("{i:03}"), ..Default::default() }).unwrap();
    }
    prune_backups(&e.game);
    let left: Vec<String> = std::fs::read_dir(backup_root(&e.game))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(left.len(), 5);
    assert!(!left.contains(&"000".to_string()) && left.contains(&"007".to_string()));
    assert!(undo(&e.game, "../x", &e.index, "1.21.1", Loader::Fabric).is_err());
    assert!(matches!(undo(&e.game, "nope", &e.index, "1.21.1", Loader::Fabric), Err(Error::NotFound(_))));
}

/// Réseau réel, copie TEMPORAIRE d'un pack (jamais d'écriture dans APPDATA) : Fabric API retirée, le plan doit
/// proposer de l'installer. `cargo test -p cubelink-core --lib -- --ignored --nocapture plan_reel_fabric_api_retiree`.
#[tokio::test]
#[ignore = "réseau réel"]
async fn plan_reel_fabric_api_retiree() {
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let src = PathBuf::from(appdata).join("app.cubelink.launcher").join("instances").join("fabulously-optimized");
    let inst: crate::types::Instance =
        serde_json::from_str(&std::fs::read_to_string(src.join("instance.json")).unwrap()).unwrap();
    let e = env();
    let mut removed = Vec::new();
    for m in mods::list(&src.join("minecraft")).unwrap() {
        let from = src.join("minecraft/mods").join(&m.file);
        let is_api = m.enabled && jar_meta(&from).is_some_and(|meta| meta.mods.iter().any(|x| x.id == "fabric-api"));
        if is_api {
            removed.push(m.file);
            continue;
        }
        std::fs::copy(&from, e.game.join("mods").join(&m.file)).unwrap();
    }
    println!("== {} ({} {:?}) : retiré {:?}", inst.name, inst.minecraft, inst.loader.loader, removed);
    assert!(!removed.is_empty(), "Fabric API absente de l'instance d'origine");
    let p = Providers { modrinth: ModrinthClient::new("cubelink-test"), cf: CfApi::new(), allow_loopback: false };
    let t = std::time::Instant::now();
    let prep = plan(&p, &inst.minecraft, inst.loader.loader, &e.game, &e.store, &e.index, &dlo(), &|d, t, l| {
        println!("   [{d}/{t}] {l}")
    })
    .await
    .unwrap();
    println!("plan en {:?}", t.elapsed());
    for a in &prep.plan.actions {
        println!("ACTION {} [{}] {} | {:?} | {:?}", a.id, a.kind, a.title, a.detail, a.issue_files);
    }
    for u in &prep.plan.unresolved {
        println!("NON RESOLU {} ({}) : {} -> {} {:?}", u.mod_name, u.file, u.message, u.reason, u.page_url);
    }
    assert!(
        prep.plan.actions.iter().any(|a| a.kind == "install" && a.title.starts_with("Installer Fabric API")),
        "{:?}",
        prep.plan
    );
    let ids: Vec<String> = prep.plan.actions.iter().map(|a| a.id.clone()).collect();
    let r =
        apply(&prep, &ids, &e.game, &e.store, &e.index, &inst.minecraft, inst.loader.loader, &|_, _, _| {}).unwrap();
    println!("appliqué : {:?} ; échecs : {:?} ; problèmes restants : {}", r.applied, r.failed, r.check.issues.len());
    for i in &r.check.issues {
        println!("   [{}] {} : {}", i.kind, i.mod_name, i.message);
    }
}

/// Réseau réel sur une copie TEMPORAIRE de l'instance `CUBELINK_FIX_INSTANCE` (dossier sous APPDATA, jamais modifié) :
/// imprime le plan puis l'applique à la copie.
/// `CUBELINK_FIX_INSTANCE=trop-styl cargo test -p cubelink-core --lib -- --ignored --nocapture plan_reel_instance`.
#[tokio::test]
#[ignore = "réseau réel"]
async fn plan_reel_instance() {
    let (Some(appdata), Ok(name)) = (std::env::var_os("APPDATA"), std::env::var("CUBELINK_FIX_INSTANCE")) else {
        return;
    };
    let src = PathBuf::from(appdata).join("app.cubelink.launcher").join("instances").join(name);
    let inst: crate::types::Instance =
        serde_json::from_str(&std::fs::read_to_string(src.join("instance.json")).unwrap()).unwrap();
    let e = env();
    for m in mods::list(&src.join("minecraft")).unwrap() {
        std::fs::copy(src.join("minecraft/mods").join(&m.file), e.game.join("mods").join(&m.file)).unwrap();
    }
    let before = mod_check::check(&e.game, &inst.minecraft, loader_str(inst.loader.loader)).unwrap();
    println!(
        "== {} ({} {:?}) : {} problème(s) au départ",
        inst.name,
        inst.minecraft,
        inst.loader.loader,
        before.issues.len()
    );
    for i in &before.issues {
        println!("   [{}] {} : {}", i.kind, i.mod_name, i.message);
    }
    let p = Providers { modrinth: ModrinthClient::new("cubelink-test"), cf: CfApi::new(), allow_loopback: false };
    let t = std::time::Instant::now();
    let prep = plan(&p, &inst.minecraft, inst.loader.loader, &e.game, &e.store, &e.index, &dlo(), &|d, t, l| {
        println!("   [{d}/{t}] {l}")
    })
    .await
    .unwrap();
    println!("plan en {:?}", t.elapsed());
    for a in &prep.plan.actions {
        println!("ACTION {} [{}] {} | {:?}", a.id, a.kind, a.title, a.detail);
    }
    for u in &prep.plan.unresolved {
        println!("NON RESOLU {} ({}) : {} -> {}", u.mod_name, u.file, u.message, u.reason);
    }
    let ids: Vec<String> = prep.plan.actions.iter().map(|a| a.id.clone()).collect();
    let r =
        apply(&prep, &ids, &e.game, &e.store, &e.index, &inst.minecraft, inst.loader.loader, &|_, _, _| {}).unwrap();
    println!("appliqué : {:?} ; échecs : {:?} ; problèmes restants : {}", r.applied, r.failed, r.check.issues.len());
    for i in &r.check.issues {
        println!("   [{}] {} : {}", i.kind, i.mod_name, i.message);
    }
}
