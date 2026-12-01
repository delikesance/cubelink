use super::*;
use crate::store::link::same_file;

fn w(p: &Path, content: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn mmc_pack(comps: &[(&str, &str)]) -> String {
    let c: Vec<Value> = comps.iter().map(|(u, v)| serde_json::json!({"uid": u, "version": v})).collect();
    serde_json::json!({"formatVersion": 1, "components": c}).to_string()
}

fn prism(instances: &Path, dir: &str, name: &str, comps: &[(&str, &str)]) -> PathBuf {
    let d = instances.join(dir);
    w(&d.join("instance.cfg"), format!("[General]\r\nInstanceType=OneSix\r\nname={name}\r\n").as_bytes());
    w(&d.join("mmc-pack.json"), mmc_pack(comps).as_bytes());
    d
}

fn cf(instances: &Path, dir: &str, name: &str, mc: &str, loader: Option<&str>) -> PathBuf {
    let d = instances.join(dir);
    let base = loader.map(|l| serde_json::json!({"name": l, "minecraftVersion": mc}));
    w(
        &d.join("minecraftinstance.json"),
        serde_json::json!({"name": name, "gameVersion": mc, "baseModLoader": base}).to_string().as_bytes(),
    );
    d
}

fn modrinth_db(root: &Path, rows: &[(&str, &str, &str, &str, Option<&str>)]) {
    fs::create_dir_all(root).unwrap();
    let c = rusqlite::Connection::open(root.join("app.db")).unwrap();
    c.execute_batch("CREATE TABLE profiles (path TEXT PRIMARY KEY, name TEXT, icon_path TEXT, game_version TEXT, mod_loader TEXT, mod_loader_version TEXT, created INTEGER)").unwrap();
    for (path, name, mc, loader, ver) in rows {
        c.execute("INSERT INTO profiles (path, name, game_version, mod_loader, mod_loader_version, created) VALUES (?1, ?2, ?3, ?4, ?5, 0)", rusqlite::params![path, name, mc, loader, ver]).unwrap();
        fs::create_dir_all(root.join("profiles").join(path)).unwrap();
    }
}

fn lone(l: Loader, v: &str) -> LoaderSpec {
    LoaderSpec { loader: l, version: v.into() }
}

#[test]
fn prism_lit_version_loader_nom_et_dossier_de_jeu() {
    let t = tempfile::tempdir().unwrap();
    let i = t.path();
    prism(
        i,
        "a",
        "Fabric Pack",
        &[
            ("net.minecraft", "1.21.1"),
            ("net.fabricmc.intermediary", "1.21.1"),
            ("net.fabricmc.fabric-loader", "0.16.5"),
        ],
    );
    prism(
        i,
        "b",
        "Forge Pack",
        &[("org.lwjgl3", "3.3.1"), ("net.minecraft", "1.20.1"), ("net.minecraftforge", "47.2.0")],
    );
    prism(i, "c", "Neo Pack", &[("net.minecraft", "1.21.1"), ("net.neoforged", "21.1.77")]);
    prism(i, "d", "Quilt Pack", &[("net.minecraft", "1.20.4"), ("org.quiltmc.quilt-loader", "0.26.0")]);
    prism(i, "e", "Vanilla", &[("net.minecraft", "1.8.9")]);
    prism(i, "f", "Vieux", &[("net.minecraft", "1.12.2"), ("net.minecraftforge", "1.12.2-14.23.5.2860")]);
    prism(i, "g", "Lite", &[("net.minecraft", "1.8.9"), ("com.mumfrey.liteloader", "1.8.9")]);
    w(&i.join("d/.minecraft/mods/x.jar"), b"x");
    w(&i.join("a/minecraft/mods/y.jar.disabled"), b"y");
    w(&i.join("a/minecraft/mods/z.jar"), b"z");
    fs::create_dir_all(i.join("a/minecraft/saves/Monde")).unwrap();
    let list = scan_prism_dir(i);
    let by = |n: &str| list.iter().find(|d| d.name == n).unwrap_or_else(|| panic!("{n}")).clone();
    let a = by("Fabric Pack");
    assert_eq!(
        (a.minecraft.as_str(), a.loader.clone(), a.mod_count, a.has_saves),
        ("1.21.1", lone(Loader::Fabric, "0.16.5"), 2, true)
    );
    assert_eq!(by("Forge Pack").loader, lone(Loader::Forge, "47.2.0"));
    assert_eq!(by("Neo Pack").loader, lone(Loader::NeoForge, "21.1.77"));
    assert_eq!(by("Quilt Pack").loader, lone(Loader::Quilt, "0.26.0"));
    assert_eq!(by("Vanilla").loader, lone(Loader::Vanilla, ""));
    assert_eq!(by("Vieux").loader, lone(Loader::Forge, "14.23.5.2860"));
    assert!(by("Lite").unsupported.as_deref().unwrap().contains("LiteLoader"));
    // `.minecraft` quand `minecraft` n'existe pas.
    let q = by("Quilt Pack");
    assert!(q.game_dir().ends_with(".minecraft"));
    assert_eq!(q.mod_count, 1);
    assert!(a.game_dir().ends_with("minecraft") && !a.game_dir().ends_with(".minecraft"));
}

#[test]
fn prism_ignore_les_dossiers_illisibles_et_tolere_bom() {
    let t = tempfile::tempdir().unwrap();
    let i = t.path();
    let d = prism(i, "ok", "x", &[("net.minecraft", "1.21.1")]);
    w(&d.join("instance.cfg"), "\u{feff}[General]\r\nname = Avec BOM \r\n".as_bytes());
    // mmc-pack.json corrompu, sans net.minecraft, ou sans instance.cfg.
    let bad = prism(i, "bad", "Bad", &[("net.minecraft", "1.21.1")]);
    w(&bad.join("mmc-pack.json"), b"{pas du json");
    prism(i, "nomc", "NoMc", &[("net.fabricmc.fabric-loader", "0.16.5")]);
    w(&i.join("nocfg/mmc-pack.json"), mmc_pack(&[("net.minecraft", "1.21.1")]).as_bytes());
    w(&i.join(".hidden/instance.cfg"), b"name=h");
    fs::create_dir_all(i.join("_LAUNCHER_TEMP")).unwrap();
    let list = scan_prism_dir(i);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Avec BOM");
    // Sans clé `name`, le nom du dossier.
    w(&d.join("instance.cfg"), b"InstanceType=OneSix\n");
    assert_eq!(scan_prism_dir(i)[0].name, "ok");
}

#[test]
fn curseforge_lit_les_formats_de_loader() {
    let t = tempfile::tempdir().unwrap();
    let i = t.path();
    cf(i, "forge", "Forge", "1.20.1", Some("forge-47.2.0"));
    cf(i, "fabric", "Fabric", "1.21.1", Some("fabric-0.16.5-1.21.1"));
    cf(i, "neo", "Neo", "1.21.1", Some("neoforge-21.1.77"));
    cf(i, "quilt", "Quilt", "1.20.1", Some("quilt-0.26.0"));
    cf(i, "van", "Vanille", "1.20.1", None);
    cf(i, "lite", "Lite", "1.12.2", Some("liteloader-1.12.2"));
    cf(i, "bad", "Bad", "1.20.1", Some("forge"));
    w(&i.join("nomc/minecraftinstance.json"), b"{\"name\":\"x\"}");
    w(&i.join("junk/minecraftinstance.json"), b"[[");
    w(&i.join("forge/mods/a.jar"), b"a");
    w(&i.join("forge/mods/readme.txt"), b"a");
    let list = scan_curseforge_dir(i);
    let by = |n: &str| list.iter().find(|d| d.name == n).unwrap_or_else(|| panic!("{n}")).clone();
    assert_eq!(by("Forge").loader, lone(Loader::Forge, "47.2.0"));
    assert_eq!(by("Forge").mod_count, 1);
    assert_eq!(by("Fabric").loader, lone(Loader::Fabric, "0.16.5"));
    assert_eq!(by("Neo").loader, lone(Loader::NeoForge, "21.1.77"));
    assert_eq!(by("Quilt").loader, lone(Loader::Quilt, "0.26.0"));
    assert_eq!(by("Vanille").loader, lone(Loader::Vanilla, ""));
    assert!(by("Lite").unsupported.is_some());
    assert!(by("Bad").unsupported.is_some());
    assert_eq!(list.len(), 7, "nomc et junk sont ignorés");
    assert_eq!(by("Forge").game_dir(), PathBuf::from(&by("Forge").path));
}

#[test]
fn modrinth_lit_app_db_sans_la_modifier() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("ModrinthApp");
    modrinth_db(
        &root,
        &[
            ("Pack One", "Pack Un", "1.21.1", "fabric", Some("0.16.5")),
            ("vanilla", "Vanilla", "1.21", "vanilla", None),
            ("neo", "Neo", "1.21.1", "neoforge", Some("21.1.77")),
            ("lite", "Lite", "1.12.2", "liteloader", None),
            ("sansversion", "SV", "1.20.1", "forge", None),
            ("..", "Evil", "1.21", "vanilla", None),
        ],
    );
    w(&root.join("profiles/Pack One/mods/a.jar"), b"a");
    // Profil dont le dossier n'existe plus.
    let c = rusqlite::Connection::open(root.join("app.db")).unwrap();
    c.execute("INSERT INTO profiles (path, name, game_version, mod_loader) VALUES ('ghost','G','1.21','vanilla')", [])
        .unwrap();
    drop(c);
    let before = fs::read(root.join("app.db")).unwrap();
    let list = scan_modrinth(&root);
    let names: Vec<&str> = list.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names.len(), 5, "{names:?}");
    let by = |n: &str| list.iter().find(|d| d.name == n).unwrap().clone();
    assert_eq!(by("Pack Un").loader, lone(Loader::Fabric, "0.16.5"));
    assert_eq!(by("Pack Un").mod_count, 1);
    assert_eq!(by("Vanilla").loader, lone(Loader::Vanilla, ""));
    assert_eq!(by("Neo").loader, lone(Loader::NeoForge, "21.1.77"));
    assert!(by("Lite").unsupported.is_some());
    assert_eq!(by("SV").loader, lone(Loader::Forge, ""));
    assert_eq!(by("Pack Un").game_dir(), root.join("profiles/Pack One"));
    // Rien n'a été écrit à côté de la base d'origine.
    assert_eq!(fs::read(root.join("app.db")).unwrap(), before);
    let mut files: Vec<String> =
        fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files, ["app.db", "profiles"]);
}

#[test]
fn modrinth_schema_inattendu_ou_base_illisible_donne_une_liste_vide() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    assert!(scan_modrinth(root).is_empty(), "pas de base");
    w(&root.join("app.db"), b"ceci n'est pas du sqlite");
    assert!(scan_modrinth(root).is_empty(), "base illisible");
    fs::remove_file(root.join("app.db")).unwrap();
    let c = rusqlite::Connection::open(root.join("app.db")).unwrap();
    c.execute_batch("CREATE TABLE profiles (id INTEGER, titre TEXT); CREATE TABLE autre (x TEXT)").unwrap();
    drop(c);
    assert!(scan_modrinth(root).is_empty(), "colonnes absentes");
}

#[test]
fn modrinth_lit_aussi_le_journal_wal() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("m");
    modrinth_db(&root, &[("p", "Profil", "1.21.1", "vanilla", None)]);
    // L'app tourne : une ligne vient d'être écrite et n'est que dans le journal (connexion gardée ouverte).
    let c = rusqlite::Connection::open(root.join("app.db")).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    c.execute("INSERT INTO profiles (path, name, game_version, mod_loader) VALUES ('q','Neuf','1.20.1','vanilla')", [])
        .unwrap();
    fs::create_dir_all(root.join("profiles/q")).unwrap();
    let list = scan_modrinth(&root);
    assert!(list.iter().any(|d| d.name == "Neuf"), "{list:?}");
    drop(c);
}

#[test]
fn scan_known_cherche_les_dossiers_de_chaque_systeme() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    // Windows
    let appdata = t.path().join("AppData");
    prism(&appdata.join("PrismLauncher/instances"), "w", "PrismWin", &[("net.minecraft", "1.21.1")]);
    modrinth_db(&appdata.join("ModrinthApp"), &[("m", "ModWin", "1.21.1", "vanilla", None)]);
    cf(&home.join("curseforge/minecraft/Instances"), "c", "CfWin", "1.20.1", Some("forge-47.2.0"));
    // Linux, natif et Flatpak
    prism(&home.join(".local/share/PrismLauncher/instances"), "l", "PrismLinux", &[("net.minecraft", "1.20.1")]);
    prism(
        &home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher/instances"),
        "f",
        "PrismFlat",
        &[("net.minecraft", "1.20.1")],
    );
    modrinth_db(
        &home.join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp"),
        &[("m", "ModFlat", "1.21.1", "vanilla", None)],
    );
    let roots = Roots { appdata: Some(appdata), home: Some(home.clone()), data_home: Some(home.join(".local/share")) };
    let mut names: Vec<String> = scan_known(&roots).into_iter().map(|d| d.name).collect();
    names.sort();
    assert_eq!(names, ["CfWin", "ModFlat", "ModWin", "PrismFlat", "PrismLinux", "PrismWin"]);
    // Rien d'installé : liste vide, jamais d'erreur.
    let empty = Roots { appdata: Some(t.path().join("rien")), home: Some(t.path().join("nope")), data_home: None };
    assert!(scan_known(&empty).is_empty());
    assert!(scan_known(&Roots::default()).is_empty());
    // Doublon : `data_home` = `~/.local/share` donne le même dossier que lui-même, une seule fois.
    let twice = Roots { appdata: None, home: Some(home.clone()), data_home: Some(home.join(".local/share")) };
    assert_eq!(scan_known(&twice).iter().filter(|d| d.name == "PrismLinux").count(), 1);
}

#[test]
fn scan_folder_accepte_instance_dossier_d_instances_ou_racine() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("Prism");
    let inst = prism(&root.join("instances"), "p", "P", &[("net.minecraft", "1.21.1")]);
    assert_eq!(scan_folder(&inst).len(), 1, "une instance");
    assert_eq!(scan_folder(&root.join("instances")).len(), 1, "dossier d'instances");
    assert_eq!(scan_folder(&root).len(), 1, "racine du lanceur");
    let mr = t.path().join("Modrinth");
    modrinth_db(&mr, &[("a", "A", "1.21.1", "vanilla", None), ("b", "B", "1.21.1", "vanilla", None)]);
    assert_eq!(scan_folder(&mr).len(), 2, "racine Modrinth");
    let one = scan_folder(&mr.join("profiles/b"));
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].name, "B");
    let cfroot = t.path().join("cf");
    cf(&cfroot.join("Instances"), "x", "X", "1.20.1", None);
    assert_eq!(scan_folder(&cfroot).len(), 1);
    assert!(scan_folder(&t.path().join("inexistant")).is_empty());
    // Un dossier quelconque (le parent de toutes les racines) ne déclenche pas de recherche récursive.
    assert!(scan_folder(t.path()).is_empty());
}

#[test]
fn load_instance_relit_depuis_le_disque_et_refuse_le_reste() {
    let t = tempfile::tempdir().unwrap();
    let inst = prism(&t.path().join("instances"), "p", "P", &[("net.minecraft", "1.21.1")]);
    let d = load_instance(&inst, Launcher::Prism).unwrap();
    assert_eq!(d.name, "P");
    assert!(load_instance(&inst, Launcher::Curseforge).is_err(), "mauvais lanceur");
    assert!(load_instance(&t.path().join("rien"), Launcher::Prism).is_err());
    assert!(load_instance(t.path(), Launcher::Prism).is_err(), "dossier quelconque");
    let mr = t.path().join("M");
    modrinth_db(&mr, &[("a", "A", "1.21.1", "fabric", Some("0.16.5"))]);
    assert_eq!(
        load_instance(&mr.join("profiles/a"), Launcher::Modrinth).unwrap().loader,
        lone(Loader::Fabric, "0.16.5")
    );
}

// ----- import -----

struct Env {
    _t: tempfile::TempDir,
    src: PathBuf,
    store: PathBuf,
    index: StoreIndex,
    instances: InstanceStore,
}

/// Une instance Prism Fabric avec mods, configs, monde, options, pack de ressources et shader.
fn env() -> Env {
    let t = tempfile::tempdir().unwrap();
    let store = t.path().join("store");
    fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(t.path().join("index.db")).unwrap();
    let instances = InstanceStore::new(t.path().join("instances"));
    let src = prism(
        &t.path().join("prism/instances"),
        "pack",
        "Mon Pack",
        &[("net.minecraft", "1.21.1"), ("net.fabricmc.fabric-loader", "0.16.5")],
    );
    let g = src.join("minecraft");
    w(&g.join("mods/sodium.jar"), b"jar sodium");
    w(&g.join("mods/lithium.jar.disabled"), b"jar lithium");
    w(&g.join("mods/sub/dossier.jar"), b"jar dans un sous-dossier");
    w(&g.join("mods/dup.jar"), b"jar sodium");
    w(&g.join("mods/tool.exe"), b"MZ");
    w(&g.join("config/sodium.json"), b"{\"a\":1}");
    w(&g.join("saves/Monde/level.dat"), b"niveau");
    w(&g.join("saves/Monde/region/r.0.0.mca"), b"region");
    w(&g.join("saves/Monde/session.lock"), b"lock");
    w(&g.join("options.txt"), b"fov:70");
    w(&g.join("servers.dat"), b"srv");
    w(&g.join("resourcepacks/pack.zip"), b"zip pack");
    w(&g.join("shaderpacks/bsl.zip"), b"zip shader");
    w(&g.join("shaderpacks/bsl.zip.txt"), b"options=1");
    w(&g.join("logs/latest.log"), b"ne pas importer");
    w(&g.join("crash-reports/c.txt"), b"ne pas importer");
    w(&g.join(".fabric/x"), b"ne pas importer");
    w(&g.join("versions/x.jar"), b"ne pas importer");
    Env { _t: t, src, store, index, instances }
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            } else {
                out.push((p.strip_prefix(dir).unwrap().display().to_string(), fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

fn run(e: &Env, params: &ImportParams) -> Result<Instance> {
    let det = load_instance(&e.src, Launcher::Prism).unwrap();
    import_instance(&det, params, &e.instances, &e.store, &e.index, None, Arc::new(AtomicBool::new(false)))
}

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
