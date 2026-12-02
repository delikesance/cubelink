use super::*;

#[test]
fn protected_paths() {
    for p in [
        "saves/x/level.dat",
        "screenshots/a.png",
        "logs/latest.log",
        "options.txt",
        "servers.dat",
        "mods/.cubelink-backup/x/a.jar",
        ".cubelink-pack-backup/x",
        "Options.TXT",
    ] {
        assert!(protected(p), "{p}");
    }
    for p in ["config/options.txt", "mods/a.jar", "saves", "resourcepacks/x.zip", "config/saves.toml"] {
        assert!(!protected(p), "{p}");
    }
}

// ---------- Détection ----------
