//! Tests du filtrage des mods et des réglages du serveur.

use super::install_types::check_token;
use super::*;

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
