use super::*;

#[cfg(unix)]
fn fake_java(dir: &Path, name: &str, version: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\necho 'openjdk version \"{version}\" 2024-01-16' >&2\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// #71 : le Java des Paramètres n'est qu'un candidat. Un Java 17 pour un serveur qui veut Java 21 est ignoré au profit
/// du Java 21 déjà installé ; un Java qui convient est gardé.
#[cfg(unix)]
#[tokio::test]
async fn resolve_java_ignore_le_reglage_dont_la_version_ne_convient_pas() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("java");
    let jre21 = root.join("temurin-21");
    let exe21 = fake_java(&jre21.join("bin"), "java", "21.0.2");
    std::fs::write(jre21.join("release"), "JAVA_VERSION=\"21.0.2\"\n").unwrap();
    let j17 = fake_java(dir.path(), "j17", "17.0.9");

    assert_eq!(resolve_java(&root, 21, Some(&j17)).await.unwrap(), exe21);
    assert_eq!(resolve_java(&root, 17, Some(&j17)).await.unwrap(), j17);
    // Réglage introuvable : même repli que pour une version inadaptée.
    assert_eq!(resolve_java(&root, 21, Some(&dir.path().join("absent"))).await.unwrap(), exe21);
}

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn log_message_formats() {
    assert_eq!(log_message("[12:00:00] [Server thread/INFO]: Done (3.2s)! For help"), "Done (3.2s)! For help");
    assert_eq!(log_message("[12:00:00] [Server thread/INFO] (Minecraft) Done (3.2s)!"), "Done (3.2s)!");
    assert_eq!(
        log_message("[12:00:00] [Server thread/INFO] [minecraft/DedicatedServer]: Done (1s)!"),
        "[minecraft/DedicatedServer]: Done (1s)!"
    );
    assert_eq!(log_message("Done (1s)!\r\n"), "Done (1s)!");
    assert_eq!(log_message("[12:00:00]"), "[12:00:00]");
    assert_eq!(log_message("[12:00:00] [Server thread/INFO]: <Alice> Done ("), "<Alice> Done (");
    assert_eq!(log_message(""), "");
}

#[test]
fn ready_and_save_lines() {
    assert!(is_ready_line("[19:43:19] [Server thread/INFO]: Done (4.5s)! For help, type \"help\""));
    assert!(is_ready_line("[19:43:19] [Server thread/INFO] (Minecraft) Done (4.5s)! For help, type \"help\""));
    assert!(!is_ready_line("[19:43:19] [Server thread/INFO]: <Bob> Done (fake)"));
    assert!(!is_ready_line("[19:43:19] [Server thread/INFO]: Preparing spawn area: 80%"));
    assert!(is_saved_line("[19:43:19] [Server thread/INFO]: Saved the game"));
    assert!(is_saved_line("[19:43:19] [Server thread/INFO] (Minecraft) Saved the game"));
    assert!(is_saved_line("[19:43:19] [Server thread/INFO]: Saved the world"));
    assert!(!is_saved_line("[19:43:19] [Server thread/INFO]: <Bob> Saved the game"));
    assert!(!is_saved_line("[19:43:19] [Server thread/INFO]: Saving the game (this may take a moment!)"));
    assert!(is_save_off_line("[19:43:19] [Server thread/INFO]: Automatic saving is now disabled"));
    assert!(is_save_off_line("[19:43:19] [Server thread/INFO]: Saving is already turned off"));
    assert!(!is_save_off_line("[19:43:19] [Server thread/INFO]: Automatic saving is now enabled"));
    assert!(is_save_on_line("[19:43:19] [Server thread/INFO]: Automatic saving is now enabled"));
    assert!(is_save_on_line("[19:43:19] [Server thread/INFO]: Saving is already turned on"));
    assert!(!is_save_on_line("[19:43:19] [Server thread/INFO]: <Bob> Automatic saving is now enabled"));
}

fn lines(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| s.to_string()).collect()
}

#[test]
fn failure_diagnosis() {
    let fabric = lines(&[
            "[12:00:00] [main/INFO] (FabricLoader) Loading 40 mods",
            "[12:00:01] [main/ERROR] (FabricLoader) Could not execute entrypoint stage 'main' due to errors, provided by 'create'!",
        ]);
    assert_eq!(diagnose_failure(&fabric).as_deref(), Some("create (point d'entrée en échec)"));
    let deps =
        lines(&["[12:00:01] [main/ERROR]: - Mod 'Fabric API' (fabric-api) 0.100.0 requires version 0.105 of mod 'x'"]);
    assert_eq!(diagnose_failure(&deps).as_deref(), Some("Fabric API (fabric-api)"));
    let neo = lines(&[
        "[12:00:01] [main/ERROR]: Mod ID: 'jei', Requested by: 'foo', Expected range: '[19,)', Actual version: '18'",
    ]);
    assert_eq!(diagnose_failure(&neo).as_deref(), Some("jei"));
    let mixin = lines(&["[12:00:01] [main/ERROR]: Mixin apply for mod sodium failed sodium.mixins.json"]);
    assert_eq!(diagnose_failure(&mixin).as_deref(), Some("sodium"));
    assert_eq!(diagnose_failure(&lines(&["[12:00:01] [main/INFO]: rien d'utile"])), None);
    assert_eq!(diagnose_failure(&[]), None);
}

#[test]
fn eula_and_properties() {
    let t = tempfile::tempdir().unwrap();
    assert!(!eula_accepted(t.path()));
    std::fs::write(t.path().join("eula.txt"), "#x\neula=false\n").unwrap();
    assert!(!eula_accepted(t.path()));
    std::fs::write(t.path().join("eula.txt"), eula_text()).unwrap();
    assert!(eula_accepted(t.path()));

    let out = render_server_properties("", 25599);
    assert_eq!(
            out,
            "online-mode=true\nserver-ip=127.0.0.1\nserver-port=25599\nlevel-name=world\nenable-rcon=false\nenable-query=false\nwhite-list=false\nenforce-whitelist=false\nsimulation-distance=8\n"
        );
    let existing = "#Minecraft server properties\nmotd=Chez nous\nonline-mode=false\nserver-port : 25565\nserver-ip=\nonline-mode=false\n#level-name=autre\nmax-players=5\n";
    let out = render_server_properties(existing, 4242);
    assert!(out.contains("motd=Chez nous\n"));
    assert!(out.contains("max-players=5\n"));
    assert!(out.contains("#level-name=autre\n"));
    assert_eq!(out.matches("online-mode=").count(), 1);
    assert!(out.contains("online-mode=true\n"));
    assert!(out.contains("server-ip=127.0.0.1\n"));
    assert!(out.contains("server-port=4242\n"));
    assert!(!out.contains("25565"));
    assert!(out.contains("level-name=world\n"));
    // RCON et `query` ouvrent des ports sur toutes les interfaces : forcés éteints, même si le pack les active.
    let out = render_server_properties("enable-rcon=true\nrcon.port=25575\nenable-query=true\n", 4242);
    assert!(
        out.contains("enable-rcon=false\n")
            && out.contains("enable-query=false\n")
            && out.contains("rcon.port=25575\n")
    );
    assert!(!out.contains("=true\nrcon") && !out.contains("enable-rcon=true"));
    // Liste blanche forcée éteinte, même si le pack l'active (sinon personne n'entre, #97).
    let out = render_server_properties("white-list=true\nenforce-whitelist=true\n", 4242);
    assert!(out.contains("white-list=false\n") && out.contains("enforce-whitelist=false\n"));
    assert!(!out.contains("white-list=true") && !out.contains("enforce-whitelist=true"));
    assert!(render_server_properties("", 4242).contains("white-list=false\n"));
    // Distance de simulation : 8 même si le pack en demande plus.
    let sim = render_server_properties("simulation-distance=12\nview-distance=12\n", 4242);
    assert!(
        sim.contains("simulation-distance=8\n")
            && sim.contains("view-distance=12\n")
            && !sim.contains("simulation-distance=12")
    );
    // Idempotent.
    assert_eq!(render_server_properties(&out, 4242), out);
}

#[test]
fn ports() {
    let p = free_port().unwrap();
    assert!(p > 0);
}

const GO: u64 = 1024;

#[test]
fn server_ram_follows_client_and_physical_memory() {
    // Le cas du ticket : 16 Go, jeu à 8 Go -> la moitié (4 Go), qui tient dans 16 - 8 - 3 = 5 Go.
    assert_eq!(server_ram_mb(8192, Some(16 * GO)), 4096);
    // 16 Go, jeu à 12 Go : il ne reste que 1 Go.
    assert_eq!(server_ram_mb(12 * 1024, Some(16 * GO)), 1024);
    // PC de 8 Go, jeu à 4 Go : 8 - 4 - 3 = 1 Go.
    assert_eq!(server_ram_mb(4096, Some(8 * GO)), 1024);
    // Gros PC : la moitié du jeu, plafonnée à 8 Go.
    assert_eq!(server_ram_mb(8192, Some(32 * GO)), 4096);
    assert_eq!(server_ram_mb(16 * 1024, Some(64 * GO)), 8192);
    assert_eq!(server_ram_mb(40 * 1024, Some(128 * GO)), 8192);
    // Petit jeu : plancher d'1 Go.
    assert_eq!(server_ram_mb(1024, Some(32 * GO)), 1024);
    assert_eq!(server_ram_mb(0, Some(32 * GO)), 1024);
    // Mémoire inconnue : la moitié du jeu, bornée.
    assert_eq!(server_ram_mb(8192, None), 4096);
    assert_eq!(server_ram_mb(65536, None), 8192);
    assert_eq!(server_ram_mb(1024, None), 1024);
    // Mémoire physique inférieure au jeu : pas de dépassement arithmétique, plancher d'1 Go.
    assert_eq!(server_ram_mb(8192, Some(2 * GO)), 1024);
    assert_eq!(server_ram_mb(u32::MAX, Some(u64::MAX)), 8192);
}

#[test]
fn server_ram_stays_in_bounds_and_never_exceeds_the_old_value() {
    for client in (0..=65536u32).step_by(512) {
        for phys in
            [None, Some(0), Some(2 * GO), Some(4 * GO), Some(8 * GO), Some(16 * GO), Some(32 * GO), Some(128 * GO)]
        {
            let s = server_ram_mb(client, phys);
            assert!((SERVER_RAM_MIN_MB..=SERVER_RAM_MAX_MB).contains(&s), "client {client}, phys {phys:?} -> {s}");
            // Avant le correctif, le serveur recevait la mémoire du client (bornée 1..8 Go) : jamais plus qu'avant.
            assert!(s <= client.clamp(SERVER_RAM_MIN_MB, SERVER_RAM_MAX_MB));
            if let Some(p) = phys.filter(|p| *p >= client as u64 + RESERVED_MB + SERVER_RAM_MIN_MB as u64) {
                assert!(client as u64 + s as u64 + RESERVED_MB <= p, "client {client}, phys {p} -> {s}");
            }
        }
    }
}

#[test]
fn pressure_warning_only_when_still_above_85_percent() {
    let w = |c, p| {
        let s = server_ram_mb(c, Some(p));
        ram_pressure_warning(c, s, Some(p))
    };
    // 16 Go / jeu 8 Go : le serveur est réduit à 4 Go (75 %), pas de message.
    assert_eq!(w(8192, 16 * GO), None);
    // 16 Go / jeu 12 Go : 12 + 1 = 13 Go = 81 %.
    assert_eq!(w(12 * 1024, 16 * GO), None);
    // 16 Go / jeu 14 Go : 15 Go = 94 %.
    let m = w(14 * 1024, 16 * GO).expect("message attendu");
    assert!(m.contains("16 Go") && m.contains("Baisse la mémoire du jeu"), "{m}");
    // 8 Go / jeu 4 Go : 4 + 1 = 5 Go = 62 %.
    assert_eq!(w(4096, 8 * GO), None);
    // 4 Go / jeu 4 Go : 5 Go sur 4.
    assert!(w(4096, 4 * GO).unwrap().contains("4 Go"));
    // Mémoire inconnue : pas de message.
    assert_eq!(ram_pressure_warning(8192, 4096, None), None);
    assert_eq!(ram_pressure_warning(8192, 4096, Some(0)), None);
}

#[test]
fn side_parsing_and_filtering() {
    assert_eq!(Side::parse("required"), Some(Side::Required));
    assert_eq!(Side::parse(" Unsupported "), Some(Side::Unsupported));
    assert_eq!(Side::parse("unknown"), None);
    let info = |name: &str, ids: &[&str], side: Option<Side>, client: bool| ModSideInfo {
        file_name: name.into(),
        mod_ids: ids.iter().map(|s| s.to_string()).collect(),
        server_side: side,
        declares_client_only: client,
        ..ModSideInfo::default()
    };
    let mods = vec![
        info("a.jar", &["lithium"], None, false),
        info("b.jar", &["whatever"], Some(Side::Unsupported), false),
        info("c.jar", &["Sodium"], None, false),
        info("d.jar", &["x"], None, true),
        // La donnée Modrinth explicite l'emporte sur la liste connue et sur le jar.
        info("e.jar", &["sodium"], Some(Side::Optional), true),
        info("f.jar", &["mystere"], Some(Side::Required), false),
        // e4mc publie un monde au public : écarté même s'il se déclare des deux côtés.
        info("g.jar", &["e4mc"], Some(Side::Optional), false),
    ];
    let f = filter_server_mods(&mods);
    assert_eq!(f.kept, vec!["a.jar", "e.jar", "f.jar"]);
    let skipped: Vec<&str> = f.skipped.iter().map(|s| s.file_name.as_str()).collect();
    assert_eq!(skipped, vec!["b.jar", "c.jar", "d.jar", "g.jar"]);
    assert!(f.skipped[3].reason.contains("e4mc"));
    assert!(f.skipped[1].reason.contains("sodium") || f.skipped[1].reason.contains("Sodium"));
}

fn make_jar(path: &Path, files: &[(&str, &str)]) {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (n, d) in files {
        w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(d.as_bytes()).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn jar_environment_and_sync() {
    let t = tempfile::tempdir().unwrap();
    let pack = t.path().join("pack");
    let srv = t.path().join("srv").join("mods");
    std::fs::create_dir_all(&pack).unwrap();
    make_jar(
        &pack.join("both.jar"),
        &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"both","version":"1","environment":"*"}"#)],
    );
    make_jar(
        &pack.join("client.jar"),
        &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"cl","version":"1","environment":"client"}"#)],
    );
    make_jar(&pack.join("known.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"sodium","version":"1"}"#)]);
    make_jar(
        &pack.join("quilt.jar"),
        &[(
            "quilt.mod.json",
            r#"{"schema_version":1,"quilt_loader":{"id":"q","version":"1"},"minecraft":{"environment":"client"}}"#,
        )],
    );
    make_jar(&pack.join("modrinth.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"m","version":"1"}"#)]);
    std::fs::write(pack.join("notes.txt"), "x").unwrap();
    // Reste d'une synchro précédente : retiré.
    std::fs::create_dir_all(&srv).unwrap();
    make_jar(&srv.join("stale.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"s","version":"1"}"#)]);

    assert!(jar_side_info(&pack.join("client.jar")).declares_client_only);
    assert!(!jar_side_info(&pack.join("both.jar")).declares_client_only);
    assert_eq!(jar_side_info(&pack.join("known.jar")).mod_ids, vec!["sodium".to_string()]);

    let mut side = HashMap::new();
    side.insert("modrinth.jar".to_string(), Side::Unsupported);
    let f = sync_server_mods(&pack, &srv, &side).unwrap();
    assert_eq!(f.kept, vec!["both.jar"]);
    let mut skipped: Vec<&str> = f.skipped.iter().map(|s| s.file_name.as_str()).collect();
    skipped.sort();
    assert_eq!(skipped, vec!["client.jar", "known.jar", "modrinth.jar", "quilt.jar"]);
    let mut present: Vec<String> =
        std::fs::read_dir(&srv).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    present.sort();
    assert_eq!(present, vec!["both.jar"]);
    // Lien dur vers le jar du pack, pas une copie.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) =
            (std::fs::metadata(pack.join("both.jar")).unwrap(), std::fs::metadata(srv.join("both.jar")).unwrap());
        assert_eq!((a.dev(), a.ino()), (b.dev(), b.ino()));
    }
    // Deuxième passage : même résultat.
    assert_eq!(sync_server_mods(&pack, &srv, &side).unwrap(), f);
    // Dossier du pack absent : serveur sans mods.
    assert_eq!(sync_server_mods(&t.path().join("absent"), &srv, &side).unwrap(), ModFilter::default());
    assert!(std::fs::read_dir(&srv).unwrap().next().is_none());
}

#[test]
fn server_jvm_args_heap_and_idle_release() {
    let a = server_jvm_args(4096, 21);
    assert_eq!(&a[..2], ["-Xmx4096M", "-Xms1024M"]);
    assert!(a.contains(&"-XX:+UseG1GC".to_string()) && a.contains(&"-XX:G1PeriodicGCInterval=60000".to_string()));
    assert_eq!(&server_jvm_args(768, 8)[..2], ["-Xmx768M", "-Xms768M"]);
    assert!(!server_jvm_args(2048, 8).iter().any(|x| x.contains("Periodic")));
}

#[test]
fn voice_chat_and_its_addons_stay_off_the_server() {
    let t = tempfile::tempdir().unwrap();
    let pack = t.path().join("pack");
    let srv = t.path().join("srv").join("mods");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::create_dir_all(&srv).unwrap();
    make_jar(&pack.join("lithium.jar"), &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"lithium","version":"1"}"#)]);
    make_jar(
        &pack.join("voicechat-fabric.jar"),
        &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"voicechat","version":"2.5","environment":"*"}"#)],
    );
    make_jar(
        &pack.join("addon.jar"),
        &[("fabric.mod.json", r#"{"schemaVersion":1,"id":"svc_addon","version":"1","depends":{"voicechat":"*"}}"#)],
    );
    make_jar(
        &pack.join("forge-voice.jar"),
        &[(
            "META-INF/mods.toml",
            "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"voicechat\"\nversion=\"2.5\"\n",
        )],
    );
    // Déjà copié lors d'un démarrage précédent : retiré aussi.
    std::fs::copy(pack.join("voicechat-fabric.jar"), srv.join("voicechat-fabric.jar")).unwrap();
    // Modrinth le dit « requis » côté serveur : la donnée explicite ne le garde pas.
    let mut side = HashMap::new();
    side.insert("voicechat-fabric.jar".to_string(), Side::Required);
    let f = sync_server_mods(&pack, &srv, &side).unwrap();
    assert_eq!(f.kept, vec!["lithium.jar"]);
    let mut skipped: Vec<(&str, &str)> = f.skipped.iter().map(|s| (s.file_name.as_str(), s.reason.as_str())).collect();
    skipped.sort();
    assert_eq!(
        skipped.iter().map(|s| s.0).collect::<Vec<_>>(),
        vec!["addon.jar", "forge-voice.jar", "voicechat-fabric.jar"]
    );
    assert!(skipped.iter().all(|s| s.1.starts_with("Chat vocal non pris en charge")), "{skipped:?}");
    let present: Vec<String> =
        std::fs::read_dir(&srv).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(present, vec!["lithium.jar"]);
}

#[test]
fn forge_launch_detection() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    assert_eq!(detect_forge_launch(d, Loader::Forge, "1.20.1", "47.2.0"), None);
    let platform = if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" };
    let rel = format!("libraries/net/neoforged/neoforge/21.1.77/{platform}");
    std::fs::create_dir_all(d.join(&rel).parent().unwrap()).unwrap();
    std::fs::write(d.join(&rel), "x").unwrap();
    let (args, files) = detect_forge_launch(d, Loader::NeoForge, "1.21.1", "21.1.77").unwrap();
    assert_eq!(args, vec![format!("@{rel}"), "nogui".to_string()]);
    assert_eq!(files, vec![rel]);
    // Forge ancien : jar à la racine.
    std::fs::write(d.join("forge-1.12.2-14.23.5.2860-universal.jar"), "x").unwrap();
    std::fs::write(d.join("forge-1.12.2-14.23.5.2860-installer.jar"), "x").unwrap();
    let (args, _) = detect_forge_launch(d, Loader::Forge, "1.12.2", "14.23.5.2860").unwrap();
    assert_eq!(args, vec!["-jar", "forge-1.12.2-14.23.5.2860-universal.jar", "nogui"]);
    assert_eq!(detect_forge_launch(d, Loader::Fabric, "1.21.1", "x"), None);
}

#[test]
fn tokens_are_checked() {
    assert!(check_token("v", "1.21.1").is_ok());
    assert!(check_token("v", "21.1.77-beta").is_ok());
    for bad in ["", "../x", "a b", "a/b", "a?b=c", "é"] {
        assert!(check_token("v", bad).is_err(), "{bad:?}");
    }
    assert!(check_token("v", &"1".repeat(65)).is_err());
}

/// Serveur HTTP simulé : manifeste, JSON de version, jar serveur, API Fabric.
async fn mock_world(server: &MockServer, jar: &[u8]) -> ServerSources {
    let jar_sha = sha1_hex(jar);
    let version_json = serde_json::json!({
        "downloads": {"server": {"url": format!("{}/dl/server.jar", server.uri()), "sha1": jar_sha, "size": jar.len()}},
        "javaVersion": {"majorVersion": 21}
    })
    .to_string();
    let manifest = serde_json::json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{"id": "1.21.1", "type": "release", "url": format!("{}/v/1.21.1.json", server.uri()),
                      "sha1": sha1_hex(version_json.as_bytes()), "releaseTime": "2024-08-08T12:00:00+00:00"}]
    });
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v/1.21.1.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(version_json))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dl/server.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(jar.to_vec()))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"loader": {"version": "0.17.0-beta", "stable": false}},
            {"loader": {"version": "0.16.5", "stable": true}}
        ])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/installer"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{"version": "1.0.1", "stable": true}])),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/versions/loader/1.21.1/0.16.5/1.0.1/server/jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK-fabric-launcher".to_vec()))
        .mount(server)
        .await;
    ServerSources {
        manifest_url: format!("{}/manifest.json", server.uri()),
        fabric_meta_url: server.uri(),
        quilt_meta_url: server.uri(),
        quilt_maven_url: server.uri(),
    }
}

fn request(dir: &Path, cache: Option<PathBuf>, loader: Loader, version: &str) -> InstallRequest {
    InstallRequest {
        dir: dir.to_path_buf(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader, version: version.into() },
        java_root: dir.join("java-inexistant"),
        java_override: None,
        jar_cache: cache,
        progress: None,
    }
}

#[tokio::test]
async fn vanilla_install_is_verified_cached_and_idempotent() {
    let server = MockServer::start().await;
    let jar = b"PK-fake-server-jar".to_vec();
    let sources = mock_world(&server, &jar).await;
    let installer = ServerInstaller::with_sources(sources);
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("server");
    let cache = t.path().join("cache");
    let rec = installer.install(&request(&dir, Some(cache.clone()), Loader::Vanilla, "")).await.unwrap();
    assert_eq!(rec.key, "vanilla-1.21.1-");
    assert_eq!(rec.java_major, 21);
    assert_eq!(rec.args, vec!["-jar", "server.jar", "nogui"]);
    assert_eq!(std::fs::read(dir.join("server.jar")).unwrap(), jar);
    assert_eq!(std::fs::read(cache.join(format!("server-{}.jar", sha1_hex(&jar)))).unwrap(), jar);

    // Le monde et la configuration survivent ; une installation valide est rendue telle quelle (sans réseau).
    std::fs::write(dir.join("server.properties"), "motd=x\n").unwrap();
    let before = server.received_requests().await.unwrap().len();
    let again = installer.install(&request(&dir, Some(cache.clone()), Loader::Vanilla, "")).await.unwrap();
    assert_eq!(again, rec);
    assert_eq!(server.received_requests().await.unwrap().len(), before);

    // Jar absent : réinstallation depuis le cache, sans télécharger le jar.
    std::fs::remove_file(dir.join("server.jar")).unwrap();
    installer.install(&request(&dir, Some(cache), Loader::Vanilla, "")).await.unwrap();
    assert_eq!(std::fs::read(dir.join("server.jar")).unwrap(), jar);
    let jar_downloads =
        server.received_requests().await.unwrap().iter().filter(|r| r.url.path() == "/dl/server.jar").count();
    assert_eq!(jar_downloads, 1);
    assert_eq!(std::fs::read_to_string(dir.join("server.properties")).unwrap(), "motd=x\n");
}

#[tokio::test]
async fn vanilla_install_rejects_corrupted_jar() {
    let server = MockServer::start().await;
    let sources = mock_world(&server, b"PK-good").await;
    // Le jar servi n'est pas celui annoncé.
    server.reset().await;
    let jar_sha = sha1_hex(b"PK-good");
    let vj = serde_json::json!({"downloads": {"server": {"url": format!("{}/dl/server.jar", server.uri()), "sha1": jar_sha, "size": 7}}}).to_string();
    let manifest = serde_json::json!({"latest": {"release": "1.21.1", "snapshot": "1.21.1"}, "versions": [
            {"id": "1.21.1", "type": "release", "url": format!("{}/v/1.21.1.json", server.uri()), "sha1": sha1_hex(vj.as_bytes()), "releaseTime": "2024-08-08T12:00:00+00:00"}]});
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v/1.21.1.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(vj))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dl/server.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PK-evil".to_vec()))
        .mount(&server)
        .await;
    let t = tempfile::tempdir().unwrap();
    let err = ServerInstaller::with_sources(sources)
        .install(&request(&t.path().join("s"), None, Loader::Vanilla, ""))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err}");
    assert!(!t.path().join("s").join("server.jar").exists());
    assert!(!t.path().join("s").join(RECORD_FILE).exists());
}

#[tokio::test]
async fn fabric_install_resolves_latest_stable() {
    let server = MockServer::start().await;
    let jar = b"PK-vanilla".to_vec();
    let sources = mock_world(&server, &jar).await;
    let installer = ServerInstaller::with_sources(sources);
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("server");
    let rec = installer.install(&request(&dir, None, Loader::Fabric, "")).await.unwrap();
    assert_eq!(rec.loader_version, "0.16.5");
    assert_eq!(rec.key, "fabric-1.21.1-0.16.5");
    assert_eq!(rec.args, vec!["-jar", "fabric-server-launch.jar", "nogui"]);
    assert_eq!(std::fs::read(dir.join("fabric-server-launch.jar")).unwrap(), b"PK-fabric-launcher");
    assert_eq!(std::fs::read(dir.join("server.jar")).unwrap(), jar);
    assert_eq!(
        std::fs::read_to_string(dir.join("fabric-server-launcher.properties")).unwrap(),
        "serverJar=server.jar\n"
    );
    // Changer de loader retire les jars de l'ancien et garde le reste.
    std::fs::create_dir_all(dir.join("world")).unwrap();
    std::fs::write(dir.join("world").join("level.dat"), "x").unwrap();
    let rec2 = installer.install(&request(&dir, None, Loader::Vanilla, "")).await.unwrap();
    assert_eq!(rec2.key, "vanilla-1.21.1-");
    assert!(!dir.join("fabric-server-launch.jar").exists());
    assert!(!dir.join("fabric-server-launcher.properties").exists());
    assert!(dir.join("world").join("level.dat").is_file());
}

#[tokio::test]
async fn bad_versions_are_refused_before_any_request() {
    let t = tempfile::tempdir().unwrap();
    let inst = ServerInstaller::with_sources(ServerSources {
        manifest_url: "http://127.0.0.1:1/m".into(),
        ..ServerSources::default()
    });
    let mut req = request(t.path(), None, Loader::Vanilla, "");
    req.minecraft = "../evil".into();
    assert!(matches!(inst.install(&req).await, Err(Error::Invalid(_))));
    let mut req = request(t.path(), None, Loader::Fabric, "a/b");
    req.minecraft = "1.21.1".into();
    assert!(matches!(inst.install(&req).await, Err(Error::Invalid(_))));
}

// --- Pilotage avec un faux serveur (script shell) ---------------------------------------------------------

#[cfg(unix)]
mod fake {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Faux « java » : ignore ses arguments et joue un serveur qui lit stdin.
    fn fake_java(dir: &Path, script: &str) -> PathBuf {
        let p = dir.join("fake-java.sh");
        std::fs::write(&p, format!("#!/bin/bash\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    const WORKING: &str = r#"
echo "[12:00:00] [main/INFO]: Starting"
echo "[12:00:01] [Server thread/INFO]: Done (1.0s)! For help, type \"help\""
while read -r line; do
  case "$line" in
    save-off) echo "[12:00:02] [Server thread/INFO]: Automatic saving is now disabled" ;;
    "save-all flush") echo "[12:00:02] [Server thread/INFO]: Saving the game (this may take a moment!)"; echo "[12:00:03] [Server thread/INFO]: Saved the game" ;;
    save-on) echo "[12:00:04] [Server thread/INFO]: Automatic saving is now enabled" ;;
    stop) echo "[12:00:05] [Server thread/INFO]: Stopping the server"; exit 0 ;;
  esac
done
"#;

    fn installed(dir: &Path) -> InstalledServer {
        InstalledServer {
            dir: dir.to_path_buf(),
            key: "vanilla-1.21.1-".into(),
            minecraft: "1.21.1".into(),
            loader_version: String::new(),
            java_major: 21,
            args: vec!["-jar".into(), "server.jar".into(), "nogui".into()],
            required_files: vec![],
        }
    }

    fn cfg(dir: &Path, java: &Path) -> ServerConfig {
        let mut c = ServerConfig::new(dir, java, 1024);
        c.accept_eula = true;
        c.ready_timeout = Duration::from_secs(20);
        c
    }

    /// Chaîne réelle : mémoire physique de cette machine -> `server_ram_mb` -> ligne de commande du processus serveur (`-Xmx`).
    #[tokio::test]
    async fn xmx_on_the_command_line_follows_the_machine_memory() {
        let phys = crate::sysmem::physical_memory_mb();
        assert!(phys.is_some_and(|p| p > 0), "mémoire physique illisible");
        for client in [2048u32, 8192, 16384] {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join("srv");
            let argv = t.path().join("argv.txt");
            let java = fake_java(t.path(), &format!("echo \"$@\" > '{}'\n{WORKING}", argv.display()));
            let mb = server_ram_mb(client, phys);
            let mut c = cfg(&dir, &java);
            c.ram_mb = mb;
            let server = DedicatedServer::start(&c, &installed(&dir)).await.unwrap();
            let line = std::fs::read_to_string(&argv).unwrap();
            assert!(line.starts_with(&format!("-Xmx{mb}M ")), "{line}");
            assert!(line.contains(" -XX:+UseG1GC "), "{line}");
            server.stop(Duration::from_secs(10)).await;
        }
    }

    #[tokio::test]
    async fn checkpoint_sequence_and_clean_stop() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        assert!(server.is_running());
        assert!(eula_accepted(&dir));
        let props = std::fs::read_to_string(dir.join("server.properties")).unwrap();
        assert!(props.contains(&format!("server-port={}", server.port())));
        let got = server.checkpoint(|| async { Ok::<_, Error>(42) }).await.unwrap();
        assert_eq!(got, 42);
        let log = server.recent_lines(50).join("\n");
        let (a, b, c) =
            (log.find("disabled").unwrap(), log.find("Saved the game").unwrap(), log.find("is now enabled").unwrap());
        assert!(a < b && b < c, "{log}");
        let out = server.stop(Duration::from_secs(10)).await;
        assert_eq!(out, StopOutcome { forced: false, exit_code: Some(0) });
        assert!(!server.is_running());
        // Une commande après l'arrêt échoue proprement.
        assert!(server.save_off().await.is_err());
    }

    #[tokio::test]
    async fn checkpoint_restores_saving_when_copy_fails() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        let err = server.checkpoint(|| async { Err::<(), _>(Error::Other("copie ratée".into())) }).await.unwrap_err();
        assert!(err.to_string().contains("copie ratée"));
        assert!(server.recent_lines(50).iter().any(|l| is_save_on_line(l)));
        // Même chose si la copie panique.
        let r = AssertUnwindSafe(server.checkpoint(|| async {
            panic!("boum");
            #[allow(unreachable_code)]
            Ok::<(), Error>(())
        }))
        .catch_unwind()
        .await;
        assert!(r.is_err());
        let ons = server.recent_lines(100).iter().filter(|l| is_save_on_line(l)).count();
        assert_eq!(ons, 2);
        server.stop(Duration::from_secs(10)).await;
    }

    #[tokio::test]
    async fn eula_is_required_and_stop_is_forced_after_grace() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let mut c = cfg(&dir, &java);
        c.accept_eula = false;
        assert!(matches!(DedicatedServer::start(&c, &installed(&dir)).await, Err(Error::Invalid(_))));
        assert!(!dir.join("eula.txt").exists());

        // Serveur qui ignore `stop`.
        let stubborn = fake_java(t.path(), "echo 'Done (1s)!'\nwhile true; do read -r l; sleep 0.1; done");
        let server = DedicatedServer::start(&cfg(&dir, &stubborn), &installed(&dir)).await.unwrap();
        let out = server.stop(Duration::from_millis(500)).await;
        assert!(out.forced);
        assert!(!server.is_running());
    }

    #[tokio::test]
    async fn startup_failure_reports_output_and_culprit() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(
            t.path(),
            r#"echo "[12:00:01] [main/ERROR] (FabricLoader) Could not execute entrypoint stage 'main' due to errors, provided by 'badmod'!"; exit 1"#,
        );
        let err = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("badmod"), "{msg}");
        assert!(msg.contains("code 1"), "{msg}");
    }

    /// Faux serveur qui ouvre un vrai socket TCP sur `bind:port` puis annonce `Done (` ; c'est le processus lancé par
    /// `DedicatedServer` lui-même (`exec`), comme le Java réel : le contrôle voit donc ses sockets.
    fn listening_java(dir: &Path, bind: &str, port: u16) -> PathBuf {
        let py = format!(
                "import socket,sys\ns=socket.socket()\ns.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)\ns.bind(('{bind}',{port}))\ns.listen(5)\nprint('[12:00:01] [Server thread/INFO]: Done (1s)!',flush=True)\nfor l in sys.stdin:\n    if l.strip()=='stop': sys.exit(0)\n"
            );
        std::fs::write(dir.join("listen.py"), py).unwrap();
        fake_java(dir, &format!("exec python3 {}", dir.join("listen.py").display()))
    }

    fn connectable(port: u16) -> bool {
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(500),
        )
        .is_ok()
    }

    #[tokio::test]
    async fn exposed_listener_is_noted_and_the_server_keeps_running() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let port = free_port().unwrap();
        // BlueMap est installé, mais sa config n'existait pas au premier démarrage : la garde est le filet.
        std::fs::create_dir_all(dir.join("config/bluemap")).unwrap();
        std::fs::write(dir.join("config/bluemap/other.conf"), format!("port: {port}\n")).unwrap();
        let java = listening_java(t.path(), "0.0.0.0", port);
        let server =
            DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.expect("le serveur démarre quand même");
        let msg = server.exposure_note().await.expect("écoute notée");
        assert!(
            msg.starts_with(&format!("BlueMap écoute sur le port {port} de ton réseau ; le serveur continue")),
            "{msg}"
        );
        assert!(connectable(port), "le serveur tourne toujours");
        server.kill().await;
    }

    #[tokio::test]
    async fn exposed_listener_without_known_mod_is_noted_too() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let port = free_port().unwrap();
        let java = listening_java(t.path(), "0.0.0.0", port);
        let server =
            DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.expect("le serveur démarre quand même");
        let msg = server.exposure_note().await.expect("écoute notée");
        assert!(msg.starts_with(&format!("Un mod du serveur écoute sur le port {port}")), "{msg}");
        assert!(connectable(port));
        server.kill().await;
    }

    #[tokio::test]
    async fn loopback_only_listener_is_accepted() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let port = free_port().unwrap();
        let java = listening_java(t.path(), "127.0.0.1", port);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        assert!(connectable(port));
        // Le contrôle voit bien le socket (sinon le test précédent passerait pour de mauvaises raisons).
        let all = crate::hearth::netguard::listeners_of(server.pid()).unwrap();
        assert!(all.iter().any(|l| l.port == port && crate::hearth::netguard::is_loopback(&l.addr)), "{all:?}");
        assert!(crate::hearth::netguard::audit(server.pid()).await.is_empty());
        server.stop(Duration::from_secs(10)).await;
    }

    #[tokio::test]
    async fn known_web_configs_are_bound_to_loopback_before_start() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        std::fs::create_dir_all(dir.join("config/bluemap")).unwrap();
        std::fs::create_dir_all(dir.join("config/dynmap")).unwrap();
        std::fs::write(dir.join("config/bluemap/webserver.conf"), "ip: \"0.0.0.0\"\nport: 8100\n").unwrap();
        std::fs::write(
            dir.join("config/dynmap/configuration.txt"),
            "webserver-bindaddress: 0.0.0.0\nwebserver-port: 8123\n",
        )
        .unwrap();
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("config/bluemap/webserver.conf")).unwrap(),
            "ip: \"127.0.0.1\"\nport: 8100\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config/dynmap/configuration.txt")).unwrap(),
            "webserver-bindaddress: 127.0.0.1\nwebserver-port: 8123\n"
        );
        // Squaremap et Simple Voice Chat ne sont pas installés : rien n'est créé.
        assert!(!dir.join("config/squaremap").exists() && !dir.join("config/voicechat").exists());
        server.stop(Duration::from_secs(10)).await;
    }

    #[tokio::test]
    async fn ready_timeout_kills_the_server() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), "echo 'chargement'; sleep 30");
        let mut c = cfg(&dir, &java);
        c.ready_timeout = Duration::from_millis(600);
        let err = DedicatedServer::start(&c, &installed(&dir)).await.err().unwrap();
        assert!(err.to_string().contains("pas prêt"), "{err}");
    }

    #[tokio::test]
    async fn drop_kills_the_process() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        let pid = server.pid();
        drop(server);
        for _ in 0..50 {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("le processus {pid} survit à l'abandon du serveur");
    }
}
