use super::*;

#[test]
fn import_place_les_fichiers_lie_les_jars_copie_le_reste_et_laisse_la_source_intacte() {
    let e = env();
    let before = snapshot(&e.src);
    let inst = run(&e, &ImportParams::default()).unwrap();
    assert_eq!(inst.name, "Mon Pack");
    assert_eq!(inst.minecraft, "1.21.1");
    assert_eq!(inst.loader, lone(Loader::Fabric, "0.16.5"));
    // `Instance::mod_count` compte les jars activés de `mods/` (sodium et dup), pas le désactivé ni le sous-dossier.
    assert_eq!(inst.mod_count, 2);
    let g = e.instances.game_dir(&inst.id).unwrap();
    let sg = e.src.join("minecraft");
    for rel in [
        "mods/sodium.jar",
        "mods/lithium.jar.disabled",
        "mods/sub/dossier.jar",
        "config/sodium.json",
        "saves/Monde/level.dat",
        "saves/Monde/region/r.0.0.mca",
        "options.txt",
        "servers.dat",
        "resourcepacks/pack.zip",
        "shaderpacks/bsl.zip",
        "shaderpacks/bsl.zip.txt",
    ] {
        assert_eq!(fs::read(g.join(rel)).unwrap(), fs::read(sg.join(rel)).unwrap(), "{rel}");
    }
    // Jamais importés.
    for rel in ["mods/tool.exe", "saves/Monde/session.lock", "logs", "crash-reports", ".fabric", "versions"] {
        assert!(!g.join(rel).exists(), "{rel}");
    }
    // Jars et zips de packs : liés au magasin, pas à la source.
    let sha = crate::store::hash::sha256_file(&g.join("mods/sodium.jar")).unwrap();
    let obj = e.store.join(object_rel_path(&sha).unwrap());
    assert!(same_file(&obj, &g.join("mods/sodium.jar")));
    assert!(same_file(&obj, &g.join("mods/dup.jar")), "deux jars identiques : un seul objet");
    assert!(!same_file(&sg.join("mods/sodium.jar"), &g.join("mods/sodium.jar")));
    assert!(same_file(
        &e.store.join(
            object_rel_path(&crate::store::hash::sha256_file(&g.join("resourcepacks/pack.zip")).unwrap()).unwrap()
        ),
        &g.join("resourcepacks/pack.zip")
    ));
    assert_eq!(e.index.get(&sha).unwrap().unwrap().refs, 2);
    // Ce que le jeu réécrit est copié, jamais lié (et le fichier d'options d'un shader aussi).
    for rel in ["config/sodium.json", "saves/Monde/level.dat", "options.txt", "servers.dat", "shaderpacks/bsl.zip.txt"]
    {
        assert!(!same_file(&sg.join(rel), &g.join(rel)), "{rel}");
    }
    fs::write(g.join("options.txt"), b"fov:110").unwrap();
    fs::write(g.join("saves/Monde/level.dat"), b"autre").unwrap();
    // Source octet pour octet identique, rien d'ajouté.
    assert_eq!(snapshot(&e.src), before);
    // Une seule instance, pas de fichier temporaire dans l'instance.
    assert_eq!(e.instances.list().len(), 1);
    assert!(!snapshot(&g).iter().any(|(p, _)| p.contains("cubelink-tmp")));
}

#[test]
fn le_magasin_reste_coherent_avec_les_liens() {
    let e = env();
    let inst = run(&e, &ImportParams::default()).unwrap();
    let live = crate::store::live::live_refs(&e.store, &e.index, e.instances.root()).unwrap();
    for (sha, n) in &live.counts {
        assert_eq!(e.index.get(sha).unwrap().unwrap().refs, *n, "références de {sha}");
    }
    assert!(!live.counts.is_empty());
    // Supprimer l'instance puis balayer : les objets ne servent plus.
    e.instances.delete(&inst.id).unwrap();
    let rep = crate::store::gc::sweep(&e.store, &e.index, e.instances.root(), std::time::Duration::ZERO).unwrap();
    assert!(!rep.removed.is_empty(), "{rep:?}");
}

#[test]
fn progression_croissante_et_complete() {
    let e = env();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(u32, u32)>::new()));
    let s = seen.clone();
    let det = load_instance(&e.src, Launcher::Prism).unwrap();
    let prog: FilesProgress = Arc::new(move |d, t| s.lock().unwrap().push((d, t)));
    import_instance(
        &det,
        &ImportParams::default(),
        &e.instances,
        &e.store,
        &e.index,
        Some(prog),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let v = seen.lock().unwrap().clone();
    assert!(v.windows(2).all(|p| p[0].0 <= p[1].0));
    assert_eq!(v.last().unwrap().0, v.last().unwrap().1);
    assert!(v.last().unwrap().1 >= 10);
}

#[test]
fn annulation_en_cours_supprime_l_instance_et_relache_les_references() {
    let e = env();
    let det = load_instance(&e.src, Launcher::Prism).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    // Annule après le premier fichier posé (une progression par fichier : le plan est petit).
    let prog: FilesProgress = Arc::new(move |d, _| {
        if d >= 5 {
            c2.store(true, Ordering::SeqCst);
        }
    });
    let before = snapshot(&e.src);
    let r = import_instance(&det, &ImportParams::default(), &e.instances, &e.store, &e.index, Some(prog), cancel);
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(e.instances.list().is_empty());
    assert!(!e.instances.root().join("mon-pack").exists());
    assert!(!e.index.all().unwrap().is_empty(), "des jars avaient déjà été ingérés avant l'annulation");
    assert!(e.index.all().unwrap().iter().all(|o| o.refs == 0), "références relâchées");
    assert_eq!(snapshot(&e.src), before);
}

#[test]
fn annule_avant_de_commencer_ne_cree_rien() {
    let e = env();
    let det = load_instance(&e.src, Launcher::Prism).unwrap();
    let r = import_instance(
        &det,
        &ImportParams::default(),
        &e.instances,
        &e.store,
        &e.index,
        None,
        Arc::new(AtomicBool::new(true)),
    );
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(e.instances.list().is_empty());
}

#[test]
fn trop_volumineux_ou_loader_non_gere_sont_refuses_sans_rien_creer() {
    let e = env();
    let r = run(&e, &ImportParams { max_bytes: 10, ..Default::default() });
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(e.instances.list().is_empty());
    let mut det = load_instance(&e.src, Launcher::Prism).unwrap();
    det.unsupported = Some("le loader « liteloader » n'est pas géré par Cubelink".into());
    let r = import_instance(
        &det,
        &ImportParams::default(),
        &e.instances,
        &e.store,
        &e.index,
        None,
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(&r, Err(Error::Invalid(m)) if m.contains("liteloader")));
    assert!(e.instances.list().is_empty());
}

#[test]
fn nom_choisi_nom_hostile_et_doublons() {
    let e = env();
    let a = run(&e, &ImportParams { name: Some("  Mon <Import>  ".into()), ..Default::default() }).unwrap();
    assert_eq!(a.name, "Mon -Import-");
    let b = run(&e, &ImportParams::default()).unwrap();
    let c = run(&e, &ImportParams::default()).unwrap();
    assert_eq!(b.name, c.name);
    assert_ne!(b.id, c.id, "deux imports ne se marchent pas dessus");
    let d = run(&e, &ImportParams { name: Some("...".into()), ..Default::default() }).unwrap();
    assert_eq!(d.name, "Modpack");
}

#[test]
fn noms_de_fichiers_hostiles_ignores_sans_faire_echouer_l_import() {
    let e = env();
    let g = e.src.join("minecraft");
    // Sous Linux ces noms existent vraiment ; sous Windows la création échoue et le test ne vérifie que le reste.
    for bad in ["config/a:b.toml", "config/c\\d.toml", "config/e\u{7}f.toml", "mods/mal.dll"] {
        let name = bad.rsplit('/').next().unwrap();
        let _ = fs::write(g.join("config").join(name), b"x").or_else(|_| fs::write(g.join(name), b"x"));
    }
    let _ = fs::write(g.join("mods/mal.dll"), b"x");
    let inst = run(&e, &ImportParams::default()).unwrap();
    let ig = e.instances.game_dir(&inst.id).unwrap();
    let names: Vec<String> = snapshot(&ig).into_iter().map(|(p, _)| p).collect();
    assert!(names.iter().all(|p| !p.contains(':') && !p.contains("mal.dll") && !p.contains('\u{7}')), "{names:?}");
    assert!(names.iter().any(|p| p.ends_with("sodium.json")));
}

#[cfg(unix)]
#[test]
fn liens_symboliques_jamais_suivis() {
    let e = env();
    let secret = e._t.path().join("secret.txt");
    fs::write(&secret, b"mot de passe").unwrap();
    let g = e.src.join("minecraft");
    std::os::unix::fs::symlink(&secret, g.join("config/lien.txt")).unwrap();
    std::os::unix::fs::symlink(&secret, g.join("mods/lien.jar")).unwrap();
    std::os::unix::fs::symlink(e._t.path(), g.join("saves/Dehors")).unwrap();
    std::os::unix::fs::symlink(&secret, g.join("options.txt.bak")).unwrap();
    fs::remove_file(g.join("options.txt")).unwrap();
    std::os::unix::fs::symlink(&secret, g.join("options.txt")).unwrap();
    let inst = run(&e, &ImportParams::default()).unwrap();
    let ig = e.instances.game_dir(&inst.id).unwrap();
    for rel in ["config/lien.txt", "mods/lien.jar", "saves/Dehors", "options.txt"] {
        assert!(fs::symlink_metadata(ig.join(rel)).is_err(), "{rel} ne doit pas exister");
    }
    assert!(!snapshot(&ig).iter().any(|(_, c)| c == b"mot de passe"));
    // Dossier de mods lui-même remplacé par un lien : ignoré.
    fs::remove_dir_all(g.join("mods")).unwrap();
    std::os::unix::fs::symlink(e._t.path().join("prism"), g.join("mods")).unwrap();
    let inst2 = run(&e, &ImportParams::default()).unwrap();
    assert_eq!(inst2.mod_count, 0);
}

#[test]
fn instance_sans_dossier_de_jeu_donne_une_instance_vide() {
    let t = tempfile::tempdir().unwrap();
    let d = prism(t.path(), "vide", "Vide", &[("net.minecraft", "1.21.1")]);
    let instances = InstanceStore::new(t.path().join("inst"));
    let store = t.path().join("store");
    fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(t.path().join("i.db")).unwrap();
    let det = load_instance(&d, Launcher::Prism).unwrap();
    let i = import_instance(
        &det,
        &ImportParams::default(),
        &instances,
        &store,
        &index,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(i.mod_count, 0);
}

#[test]
fn curseforge_et_modrinth_s_importent_aussi() {
    let t = tempfile::tempdir().unwrap();
    let store = t.path().join("store");
    fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(t.path().join("i.db")).unwrap();
    let instances = InstanceStore::new(t.path().join("inst"));
    let c = cf(&t.path().join("cf"), "x", "Cf Pack", "1.20.1", Some("forge-47.2.0"));
    w(&c.join("mods/a.jar"), b"a");
    w(&c.join("saves/W/level.dat"), b"w");
    w(&c.join("minecraftinstance.json.bak"), b"ne pas importer");
    let mr = t.path().join("mr");
    modrinth_db(&mr, &[("p", "Mr Pack", "1.21.1", "neoforge", Some("21.1.77"))]);
    w(&mr.join("profiles/p/mods/b.jar"), b"b");
    w(&mr.join("profiles/p/profile.json"), b"ne pas importer");
    let go = |d: DetectedInstance| {
        import_instance(
            &d,
            &ImportParams::default(),
            &instances,
            &store,
            &index,
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    };
    let a = go(load_instance(&c, Launcher::Curseforge).unwrap());
    let b = go(load_instance(&mr.join("profiles/p"), Launcher::Modrinth).unwrap());
    assert_eq!((a.loader.clone(), a.mod_count), (lone(Loader::Forge, "47.2.0"), 1));
    assert_eq!((b.loader.clone(), b.mod_count), (lone(Loader::NeoForge, "21.1.77"), 1));
    let ga = instances.game_dir(&a.id).unwrap();
    assert!(ga.join("saves/W/level.dat").is_file());
    assert!(!ga.join("minecraftinstance.json").exists() && !ga.join("minecraftinstance.json.bak").exists());
    assert!(!instances.game_dir(&b.id).unwrap().join("profile.json").exists());
}
