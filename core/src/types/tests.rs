use super::*;

#[test]
fn anciens_reglages_sans_overlay_prennent_les_defauts() {
    let old = r#"{"language":"fr","default_ram_mb":4096,"java_path":null,"trust_default":"ask","allow_relay":true,"close_on_launch":false,"relay_only":false,"share_mods":true}"#;
    let s: Settings = serde_json::from_str(old).unwrap();
    assert!(s.overlay_enabled);
    assert!(!s.open_to_all_friends, "anciens réglages : pas d'invitation automatique de tous les amis");
    assert_eq!(s.overlay_hotkey, "Ctrl+Shift+C");
    assert!(s.lan_auto);
    assert!(s.embedded_game);
    assert!(s.start_with_os);
    assert!(!s.ram_auto_migrated, "ancien fichier : la migration de la mémoire reste à faire");
    assert_eq!(s.default_ram_mb, 4096, "la valeur lue n'est pas touchée par la désérialisation");
}

/// #55 : les réglages `discovery`, `allow_relay` et `relay_only` (n0) n'existent plus ; un ancien fichier qui les
/// contient se charge sans erreur et ils disparaissent à la réécriture.
#[test]
fn anciens_reglages_n0_sont_ignores_puis_supprimes() {
    let old = r#"{"language":"fr","default_ram_mb":4096,"java_path":null,"trust_default":"ask","allow_relay":true,"close_on_launch":false,"relay_only":true,"share_mods":true,"discovery":true}"#;
    let s: Settings = serde_json::from_str(old).unwrap();
    let rewritten = serde_json::to_string(&s).unwrap();
    for k in ["discovery", "allow_relay", "relay_only"] {
        assert!(!rewritten.contains(k), "{k} : {rewritten}");
    }
}

#[test]
fn manifest_roundtrip() {
    let m = Manifest {
        name: "Create: Aeronautics".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() },
        java_major: 21,
        files: vec![ManifestFile {
            path: "mods/a.jar".into(),
            size: 1,
            sha256: "0".repeat(64),
            sha1: None,
            cf_fingerprint: None,
        }],
    };
    let s = serde_json::to_string(&m).unwrap();
    assert_eq!(serde_json::from_str::<Manifest>(&s).unwrap(), m);
    assert!(s.contains("\"neoforge\""));
}
