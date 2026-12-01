use super::*;

fn plain_spec() -> PlainSpec {
    PlainSpec {
        name: "Zip Pack".into(),
        minecraft: "1.20.1".into(),
        loader: LoaderSpec { loader: Loader::Forge, version: "47.2.0".into() },
    }
}

async fn run_plain(e: &Env, pack: &Path) -> Result<Instance> {
    import_plain(pack, &plain_spec(), &e.instances, &e.store, &e.idx, &opts(), Arc::new(AtomicBool::new(false))).await
}

#[tokio::test]
async fn plain_zip_strips_wrapping_dir_and_dot_minecraft() {
    let e = env().await;
    let pack = build_zip(
        e.tmp.path(),
        &[
            ("MyPack/.minecraft/mods/a.jar", A),
            ("MyPack/.minecraft/config/x.toml", b"a=1"),
            ("MyPack/readme.txt", b"x"),
            ("__MACOSX/junk", b"j"),
        ],
    );
    assert_eq!(detect(&pack).unwrap(), PackKind::Plain);
    let inst = run_plain(&e, &pack).await.unwrap();
    assert_eq!(inst.minecraft, "1.20.1");
    assert_eq!(inst.loader.loader, Loader::Forge);
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"a=1");
    assert!(!g.join("readme.txt").exists());
}

#[tokio::test]
async fn plain_zip_at_root_and_dangerous_rejected() {
    let e = env().await;
    let pack = build_zip(e.tmp.path(), &[("mods/a.jar", A), ("options.txt", b"fov:70")]);
    let inst = run_plain(&e, &pack).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A);
    assert_eq!(std::fs::read(g.join("options.txt")).unwrap(), b"fov:70");
    let bad = build_zip(e.tmp.path(), &[("mods/a.jar", A), ("evil.exe", b"MZ")]);
    assert!(run_plain(&e, &bad).await.is_err());
    assert_eq!(e.instances.list().len(), 1, "pas d'instance en trop après échec");
}

#[test]
fn detects_modrinth() {
    let tmp = tempfile::tempdir().unwrap();
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![]);
    let pack = build_zip(tmp.path(), &[(INDEX_NAME, &idxj)]);
    assert_eq!(detect(&pack).unwrap(), PackKind::Modrinth);
}
