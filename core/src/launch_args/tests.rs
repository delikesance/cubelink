use super::*;
use crate::loader::fabric::merge_with_vanilla;
use serde_json::{json, Value};
use std::path::Path;

fn vanilla(extra: Value) -> VersionJson {
    let mut base = json!({
        "id": "X", "mainClass": "net.minecraft.client.main.Main",
        "assetIndex": {"id":"17","url":"u","sha1":"a","size":1},
        "downloads": {"client": {"url":"u","sha1":"b","size":2}}
    });
    base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(base).unwrap()
}

fn spec(version: LaunchVersion, profile: Profile, os: Os) -> LaunchSpec {
    LaunchSpec {
        java_path: "java".into(),
        game_dir: "gd".into(),
        assets_dir: "assets".into(),
        libs_dir: "libs".into(),
        natives_dir: "nat".into(),
        client_jar: "client.jar".into(),
        version,
        profile,
        access_token: Some("SECRET-TOKEN".into()),
        version_type: "release".into(),
        ram_mb: 4096,
        os,
        arch: Arch::X86_64,
        launcher_name: "Cubelink".into(),
        launcher_version: "0.1".into(),
        extra_jvm_args: vec!["-XX:+UseG1GC".into()],
        join_server: None,
        quick_play_world: None,
    }
}

fn online() -> Profile {
    Profile::Online { name: "Steve".into(), uuid: "u-1".into() }
}
fn offline() -> Profile {
    Profile::Offline { name: "Alex".into(), uuid: "u-2".into() }
}

fn lib(rel: &str) -> String {
    Path::new("libs").join(rel).to_string_lossy().into_owned()
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn v121() -> VersionJson {
    vanilla(json!({
        "id": "1.21",
        "libraries": [
            {"name": "a:one:1"},
            {"name": "org.lwjgl:lwjgl:3.3.3:natives-windows", "rules": [{"action":"allow","os":{"name":"windows"}}]},
            {"name": "b:two:2", "rules": [{"action":"allow"},{"action":"deny","os":{"name":"osx"}}]}
        ],
        "arguments": {
            "game": ["--username", "${auth_player_name}", "--version", "${version_name}",
                "--gameDir", "${game_directory}", "--assetsDir", "${assets_root}",
                "--assetIndex", "${assets_index_name}", "--uuid", "${auth_uuid}",
                "--accessToken", "${auth_access_token}", "--xuid", "${auth_xuid}",
                "--userType", "${user_type}", "--versionType", "${version_type}",
                {"rules":[{"action":"allow","features":{"is_demo_user":true}}],"value":"--demo"},
                {"rules":[{"action":"allow","features":{"has_custom_resolution":true}}],"value":["--width","${resolution_width}"]}],
            "jvm": [
                {"rules":[{"action":"allow","os":{"name":"windows"}}],"value":"-XX:HeapDumpPath=dump.heapdump"},
                {"rules":[{"action":"allow","os":{"name":"osx"}}],"value":["-XstartOnFirstThread"]},
                "-Djava.library.path=${natives_directory}",
                "-Dminecraft.launcher.brand=${launcher_name}",
                "-Dminecraft.launcher.version=${launcher_version}",
                "-cp", "${classpath}"]
        }
    }))
}

#[test]
fn modern_121_windows_reference() {
    let cmd = build_command(&spec(LaunchVersion::Vanilla(v121()), online(), Os::Windows)).unwrap();
    let cp = format!(
        "{};{};{};client.jar",
        lib("a/one/1/one-1.jar"),
        lib("org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"),
        lib("b/two/2/two-2.jar")
    );
    let expected = strs(&[
        "-Xms512M",
        "-Xmx4096M",
        "-XX:+UseG1GC",
        "-XX:HeapDumpPath=dump.heapdump",
        "-Djava.library.path=nat",
        "-Dminecraft.launcher.brand=Cubelink",
        "-Dminecraft.launcher.version=0.1",
        "-cp",
        &cp,
        "net.minecraft.client.main.Main",
        "--username",
        "Steve",
        "--version",
        "1.21",
        "--gameDir",
        "gd",
        "--assetsDir",
        "assets",
        "--assetIndex",
        "17",
        "--uuid",
        "u-1",
        "--accessToken",
        "SECRET-TOKEN",
        "--xuid",
        "0",
        "--userType",
        "msa",
        "--versionType",
        "release",
    ]);
    assert_eq!(cmd.args, expected);
    assert_eq!(cmd.cwd, PathBuf::from("gd"));
    assert_eq!(cmd.program, PathBuf::from("java"));
}

#[test]
fn modern_osx_rules_and_separator() {
    let cmd = build_command(&spec(LaunchVersion::Vanilla(v121()), online(), Os::Osx)).unwrap();
    assert!(cmd.args.contains(&"-XstartOnFirstThread".to_string()));
    assert!(!cmd.args.iter().any(|a| a.contains("HeapDump")));
    // b:two:2 est refusée sur osx.
    let cp = cmd.args[cmd.args.iter().position(|a| a == "-cp").unwrap() + 1].clone();
    assert_eq!(cp, format!("{}:client.jar", lib("a/one/1/one-1.jar")));
    let lin = build_command(&spec(LaunchVersion::Vanilla(v121()), online(), Os::Linux)).unwrap();
    let cp = lin.args[lin.args.iter().position(|a| a == "-cp").unwrap() + 1].clone();
    assert!(cp.contains(':') && !cp.contains(';'));
}

#[test]
fn legacy_1122_reference() {
    let v = vanilla(json!({
        "id": "1.12.2",
        "assetIndex": {"id":"1.12","url":"u","sha1":"a","size":1},
        "libraries": [{"name":"a:one:1"}],
        "minecraftArguments": "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --userType ${user_type} --versionType ${version_type}"
    }));
    let mut sp = spec(LaunchVersion::Vanilla(v), online(), Os::Linux);
    sp.game_dir = "/g d".into();
    let cmd = build_command(&sp).unwrap();
    let cp = format!("{}:client.jar", lib("a/one/1/one-1.jar"));
    let expected = strs(&[
        "-Xms512M",
        "-Xmx4096M",
        "-XX:+UseG1GC",
        "-Djava.library.path=nat",
        "-Dminecraft.launcher.brand=Cubelink",
        "-Dminecraft.launcher.version=0.1",
        "-cp",
        &cp,
        "net.minecraft.client.main.Main",
        "--username",
        "Steve",
        "--version",
        "1.12.2",
        "--gameDir",
        "/g d",
        "--assetsDir",
        "assets",
        "--assetIndex",
        "1.12",
        "--uuid",
        "u-1",
        "--accessToken",
        "SECRET-TOKEN",
        "--userType",
        "msa",
        "--versionType",
        "release",
    ]);
    assert_eq!(cmd.args, expected);
}

#[test]
fn jvm_version_name_is_client_jar_stem_but_game_version_keeps_profile_id() {
    // NeoForge : `-DignoreList=client-extra,${version_name}.jar` doit viser le jar client réel (1.21.1.jar),
    // sinon il devient un module automatique en doublon du client patché.
    let profile = json!({
        "id": "neoforge-21.1.250", "inheritsFrom": "1.21",
        "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
        "arguments": {"game": [], "jvm": ["-DignoreList=client-extra,${version_name}.jar"]},
        "libraries": []
    });
    let m = merge_with_vanilla(&v121(), &profile);
    let mut sp = spec(LaunchVersion::Merged(m), offline(), Os::Linux);
    sp.client_jar = "versions/1.21.1/1.21.1.jar".into();
    let cmd = build_command(&sp).unwrap();
    assert!(cmd.args.contains(&"-DignoreList=client-extra,1.21.1.jar".to_string()), "{:?}", cmd.args);
    let i = cmd.args.iter().position(|a| a == "--version").unwrap();
    assert_eq!(cmd.args[i + 1], "neoforge-21.1.250");
}

#[test]
fn merged_fabric_profile() {
    let profile = json!({
        "id": "fabric-loader-0.16.5-1.21", "inheritsFrom": "1.21",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "arguments": {"game": [], "jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main "]},
        "libraries": [{"name":"net.fabricmc:fabric-loader:0.16.5"}]
    });
    let m = merge_with_vanilla(&v121(), &profile);
    let cmd = build_command(&spec(LaunchVersion::Merged(m), offline(), Os::Linux)).unwrap();
    let cp = format!(
        "{}:{}:{}:client.jar",
        lib("net/fabricmc/fabric-loader/0.16.5/fabric-loader-0.16.5.jar"),
        lib("a/one/1/one-1.jar"),
        lib("b/two/2/two-2.jar")
    );
    // L'argument jvm du loader est placé après `-cp ${classpath}` (vanilla d'abord, loader ensuite).
    let expected = strs(&[
        "-Xms512M",
        "-Xmx4096M",
        "-XX:+UseG1GC",
        "-Djava.library.path=nat",
        "-Dminecraft.launcher.brand=Cubelink",
        "-Dminecraft.launcher.version=0.1",
        "-cp",
        &cp,
        "-DFabricMcEmu= net.minecraft.client.main.Main ",
        "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "--username",
        "Alex",
        "--version",
        "fabric-loader-0.16.5-1.21",
        "--gameDir",
        "gd",
        "--assetsDir",
        "assets",
        "--assetIndex",
        "17",
        "--uuid",
        "u-2",
        "--accessToken",
        "0",
        "--xuid",
        "0",
        "--userType",
        "legacy",
        "--versionType",
        "release",
    ]);
    assert_eq!(cmd.args, expected);
}

#[test]
fn offline_uses_dummy_token_even_if_one_is_given() {
    let cmd = build_command(&spec(LaunchVersion::Vanilla(v121()), offline(), Os::Linux)).unwrap();
    assert!(!cmd.args.iter().any(|a| a.contains("SECRET")));
    let i = cmd.args.iter().position(|a| a == "--accessToken").unwrap();
    assert_eq!(cmd.args[i + 1], "0");
}

#[test]
fn online_without_token_is_auth_error() {
    let mut sp = spec(LaunchVersion::Vanilla(v121()), online(), Os::Linux);
    sp.access_token = None;
    assert!(matches!(build_command(&sp), Err(Error::Auth(_))));
}

#[test]
fn unknown_variable_is_invalid_with_name() {
    let v = vanilla(json!({"arguments": {"game": ["${nope_var}"], "jvm": []}}));
    let err = build_command(&spec(LaunchVersion::Vanilla(v), offline(), Os::Linux)).unwrap_err();
    match err {
        Error::Invalid(m) => assert!(m.contains("nope_var"), "{m}"),
        e => panic!("{e:?}"),
    }
}

#[test]
fn token_is_never_in_debug() {
    let sp = spec(LaunchVersion::Vanilla(v121()), online(), Os::Linux);
    let cmd = build_command(&sp).unwrap();
    assert!(cmd.args.iter().any(|a| a == "SECRET-TOKEN"));
    assert!(!format!("{cmd:?}").contains("SECRET-TOKEN"));
    assert!(!format!("{cmd:#?}").contains("SECRET-TOKEN"));
    assert!(!cmd.redacted_args().iter().any(|a| a.contains("SECRET")));
    assert!(!format!("{sp:?}").contains("SECRET-TOKEN"));
}

#[test]
fn missing_arguments_and_zero_ram_are_invalid() {
    let v = vanilla(json!({}));
    assert!(matches!(build_command(&spec(LaunchVersion::Vanilla(v), offline(), Os::Linux)), Err(Error::Invalid(_))));
    let mut sp = spec(LaunchVersion::Vanilla(v121()), offline(), Os::Linux);
    sp.ram_mb = 0;
    assert!(matches!(build_command(&sp), Err(Error::Invalid(_))));
}

#[test]
fn small_ram_caps_xms() {
    let mut sp = spec(LaunchVersion::Vanilla(v121()), offline(), Os::Linux);
    sp.ram_mb = 256;
    let c = build_command(&sp).unwrap();
    assert_eq!(&c.args[..2], ["-Xms256M", "-Xmx256M"]);
}

#[test]
fn version_quick_play() {
    for v in [
        "1.20",
        "1.20.1",
        "1.21.1",
        "26.1",
        "1.20.1-forge-47.2.0",
        "fabric-loader-0.16.5-1.21.1",
        "neoforge-21.1.77",
        "24w14a",
    ] {
        assert!(supports_quick_play(v), "{v}");
    }
    for v in ["1.19.4", "1.12.2", "1.7.10", "1.16.5-forge-36.2.39", "fabric-loader-0.14.0-1.18.2"] {
        assert!(!supports_quick_play(v), "{v}");
    }
}

#[test]
fn connexion_auto_quick_play_ou_server_port() {
    let mut v = v121();
    v.id = "1.21".into();
    let mut sp = spec(LaunchVersion::Vanilla(v.clone()), offline(), Os::Windows);
    sp.join_server = Some(("127.0.0.1".into(), 54321));
    let a = build_command(&sp).unwrap().args;
    assert_eq!(&a[a.len() - 2..], ["--quickPlayMultiplayer", "127.0.0.1:54321"]);
    assert!(!a.contains(&"--server".to_string()));

    v.id = "1.19.4".into();
    let mut sp = spec(LaunchVersion::Vanilla(v), offline(), Os::Windows);
    sp.join_server = Some(("127.0.0.1".into(), 40001));
    let a = build_command(&sp).unwrap().args;
    assert_eq!(&a[a.len() - 4..], ["--server", "127.0.0.1", "--port", "40001"]);
    assert!(!a.contains(&"--quickPlayMultiplayer".to_string()));

    let sp = spec(LaunchVersion::Vanilla(v121()), offline(), Os::Windows);
    let a = build_command(&sp).unwrap().args;
    assert!(!a.iter().any(|x| x.contains("quickPlay") || x == "--server"));
}
