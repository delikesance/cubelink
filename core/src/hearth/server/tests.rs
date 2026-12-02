//! Tests du serveur dédié : Java, lecture du journal, configuration et mémoire.

use super::config::RESERVED_MB;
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
