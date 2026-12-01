use super::*;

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
