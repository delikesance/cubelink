use super::*;

#[tokio::test]
async fn imports_fabric_pack_with_override() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1", "fabric-loader": "0.16.5"}), std_files(&e));
    let pack = build_zip(
        e.tmp.path(),
        &[(INDEX_NAME, &idxj), ("overrides/config/x.toml", b"a=1"), ("client-overrides/options.txt", b"fov:70")],
    );
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let prog: FilesProgress = Arc::new(move |d, t| s2.lock().unwrap().push((d, t)));
    let inst = import(&pack, &e.instances, &e.store, &e.idx, &opts(), Some(prog), Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();
    assert_eq!(inst.name, "Mon Pack");
    assert_eq!(inst.minecraft, "1.21.1");
    assert_eq!(inst.loader, LoaderSpec { loader: Loader::Fabric, version: "0.16.5".into() });
    assert_eq!(inst.mod_count, 2);
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A);
    assert_eq!(std::fs::read(g.join("mods/b.jar")).unwrap(), B);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"a=1");
    assert_eq!(std::fs::read(g.join("options.txt")).unwrap(), b"fov:70");
    assert_eq!(seen.lock().unwrap().last(), Some(&(2, 2)));
}

#[tokio::test]
async fn neoforge_loader_and_parse_index() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1", "neoforge": "21.1.77"}), std_files(&e));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let parsed = parse_index(&pack).unwrap();
    assert_eq!(parsed.files.len(), 2);
    assert_eq!(parsed.loader, LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() });
    assert_eq!(parsed.version_id, "1.0.0");
    let inst = run(&e, &pack, &opts()).await.unwrap();
    assert_eq!(inst.loader.loader, Loader::NeoForge);
}

#[tokio::test]
async fn bad_hash_gives_integrity_and_rollback() {
    let e = env().await;
    let mut files = std_files(&e);
    files[1] = file_json("mods/b.jar", &format!("{}/b.jar", e.server.uri()), b"autre contenu");
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1", "fabric-loader": "0.16.5"}), files);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let err = run(&e, &pack, &opts()).await.unwrap_err();
    match err {
        Error::Integrity { expected, .. } => assert!(expected.contains("mods/b.jar"), "{expected}"),
        other => panic!("{other:?}"),
    }
    assert!(e.instances.list().is_empty());
    assert!(e.instances.list_with_issues().1.is_empty());
}

#[tokio::test]
async fn fallback_url_is_used() {
    let e = env().await;
    let mut f = file_json("mods/a.jar", &format!("{}/missing.jar", e.server.uri()), A);
    f["downloads"].as_array_mut().unwrap().push(serde_json::json!(format!("{}/a.jar", e.server.uri())));
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![f]);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let inst = run(&e, &pack, &opts()).await.unwrap();
    assert_eq!(inst.loader.loader, Loader::Vanilla);
    assert_eq!(inst.mod_count, 1);
}

#[tokio::test]
async fn host_not_allowed_rejected() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), std_files(&e));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let err = run(&e, &pack, &ImportOptions::default()).await.unwrap_err();
    assert!(matches!(err, Error::Invalid(ref m) if m.contains("hôte") || m.contains("schéma")), "{err:?}");
    assert!(e.instances.list().is_empty());
    let f = file_json("mods/a.jar", "https://evil.example.com/a.jar", A);
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![f]);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))));
}

#[tokio::test]
async fn bad_pack_paths_rejected() {
    let e = env().await;
    let url = format!("{}/a.jar", e.server.uri());
    for bad in [
        "../evil.jar",
        "mods/../../evil.jar",
        "/etc/x.jar",
        "mods\\a.jar",
        "C:/x.jar",
        "mods/x.exe",
        "saves/x.dat",
        "a.jar",
        "mods//a.jar",
    ] {
        let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![file_json(bad, &url, A)]);
        let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
        assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))), "{bad}");
        assert!(parse_index(&pack).is_err(), "{bad}");
    }
    assert!(e.instances.list().is_empty());
}

#[tokio::test]
async fn dangerous_and_slip_overrides_rejected() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![]);
    for bad in [
        "overrides/run.exe",
        "overrides/scripts/x.BAT",
        "overrides/a.dll",
        "overrides/p.ps1",
        "overrides/c.cmd",
        "overrides/../evil.txt",
        "overrides/a/../../evil.txt",
        "overrides/a\\..\\evil.txt",
        "overrides//abs.txt",
        "overrides/C:evil.txt",
    ] {
        let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj), (bad, b"x")]);
        assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))), "{bad}");
    }
    assert!(e.instances.list().is_empty());
    assert!(!e.tmp.path().join("evil.txt").exists());
}

#[tokio::test]
async fn client_unsupported_is_skipped() {
    let e = env().await;
    let mut files = std_files(&e);
    files[1]["env"] = serde_json::json!({"client": "unsupported", "server": "required"});
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), files);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let inst = run(&e, &pack, &opts()).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert!(g.join("mods/a.jar").exists());
    assert!(!g.join("mods/b.jar").exists());
}

#[tokio::test]
async fn zip_bomb_rejected() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![]);
    let zeros = vec![0u8; 4 * 1024 * 1024];
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj), ("overrides/big.bin", &zeros)]);
    assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(ref m)) if m.contains("zip bomb")));
    let small = ImportOptions { max_total_bytes: 10, max_ratio: u64::MAX, ..opts() };
    assert!(matches!(run(&e, &pack, &small).await, Err(Error::Invalid(ref m)) if m.contains("zip bomb")));
    assert!(e.instances.list().is_empty());
}

#[tokio::test]
async fn cancellation_rolls_back() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), std_files(&e));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let c = Arc::new(AtomicBool::new(true));
    assert!(matches!(import(&pack, &e.instances, &e.store, &e.idx, &opts(), None, c).await, Err(Error::Cancelled)));
    assert!(e.instances.list().is_empty());
    // Annulation en cours d'import (après le premier fichier, concurrence 1).
    let c = Arc::new(AtomicBool::new(false));
    let c2 = c.clone();
    let prog: FilesProgress = Arc::new(move |_, _| c2.store(true, Ordering::SeqCst));
    let o = ImportOptions { concurrency: 1, ..opts() };
    let r = import(&pack, &e.instances, &e.store, &e.idx, &o, Some(prog), c).await;
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(e.instances.list().is_empty());
    assert!(e.instances.list_with_issues().1.is_empty());
}

#[tokio::test]
async fn missing_or_invalid_index() {
    let e = env().await;
    let pack = build_zip(e.tmp.path(), &[("overrides/a.txt", b"x")]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(ref m)) if m.contains("absent")));
    assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, b"{ pas du json")]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(_))));
    let v2 = br#"{"formatVersion":2,"name":"x","files":[],"dependencies":{"minecraft":"1.21.1"}}"#;
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, v2)]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(_))));
    let nomc = br#"{"formatVersion":1,"name":"x","files":[],"dependencies":{}}"#;
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, nomc)]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(_))));
    let notzip = e.tmp.path().join("nz.mrpack");
    std::fs::write(&notzip, b"pas un zip").unwrap();
    assert!(matches!(parse_index(&notzip), Err(Error::Invalid(_))));
    assert!(e.instances.list().is_empty());
}
