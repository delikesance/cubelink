use super::*;
use crate::mod_meta::tests::{jar, zip_bytes};

fn run(files: &[(&str, Files)], mc: &str, loader: &str) -> ModCheck {
    let d = tempfile::tempdir().unwrap();
    let mods = d.path().join("minecraft").join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    for (name, content) in files {
        jar(&mods, name, content);
    }
    check(&d.path().join("minecraft"), mc, loader).unwrap()
}

type Files<'a> = Vec<(&'a str, &'a [u8])>;

fn fab(id: &str, extra: &str) -> Vec<u8> {
    format!(r#"{{"id":"{id}","version":"1.0","name":"{}"{extra}}}"#, id.to_uppercase()).into_bytes()
}

#[test]
fn dependance_absente_et_trop_ancienne() {
    let a = fab("a", r#","depends":{"flywheel":">=1.0","gone":"*"}"#);
    let fly = br#"{"id":"flywheel","version":"0.9","name":"Flywheel"}"#.to_vec();
    let r = run(
        &[("a.jar", vec![("fabric.mod.json", &a)]), ("fly.jar", vec![("fabric.mod.json", &fly)])],
        "1.21.1",
        "fabric",
    );
    assert_eq!(r.checked, 2);
    assert_eq!(r.issues.len(), 2);
    let gone = r.issues.iter().find(|i| i.message.contains("gone")).unwrap();
    assert_eq!(
        (gone.kind.as_str(), gone.severity.as_str(), gone.message.as_str()),
        ("missing_dep", "error", "Requiert gone (absent).")
    );
    let old = r.issues.iter().find(|i| i.message.contains("Flywheel")).unwrap();
    assert_eq!(old.message, "Requiert Flywheel 1.0 ou plus récent, version installée : 0.9.");
    assert_eq!(old.related.as_deref(), Some("fly.jar"));
    assert_eq!(old.mod_name, "A");
}

#[test]
fn absente_avec_plage() {
    let a = fab("a", r#","depends":{"flywheel":">=1.0"}"#);
    let r = run(&[("a.jar", vec![("fabric.mod.json", &a)])], "1.21.1", "fabric");
    assert_eq!(r.issues[0].message, "Requiert flywheel 1.0 ou plus récent (absent).");
}

#[test]
fn satisfaite_par_provides_et_jar_imbrique_fabric() {
    let a = fab("a", r#","depends":{"old-name":"*","fabric-api-base":">=0.4","fabricloader":">=99","java":">=99"}"#);
    let b = fab("b", r#","provides":["old-name"]"#);
    let nested = fab("fabric-api-base", "");
    let nested_jar = zip_bytes(&[("fabric.mod.json", &nested)]);
    let api = fab("fabric-api", r#","jars":[{"file":"META-INF/jars/base.jar"}]"#);
    let r = run(
        &[
            ("a.jar", vec![("fabric.mod.json", &a)]),
            ("b.jar", vec![("fabric.mod.json", &b)]),
            ("api.jar", vec![("fabric.mod.json", &api), ("META-INF/jars/base.jar", &nested_jar)]),
        ],
        "1.21.1",
        "fabric",
    );
    // fabric-api-base nested en 1.0 : >=0.4 satisfait.
    assert_eq!(r.issues, vec![]);
}

#[test]
fn satisfaite_par_jarjar_neoforge() {
    let inner = zip_bytes(&[("META-INF/neoforge.mods.toml", b"[[mods]]\nmodId=\"lib\"\nversion=\"2.0\"\n")]);
    let meta = br#"{"jars":[{"identifier":{"group":"g","artifact":"lib"},"version":{"artifactVersion":"2.0"},"path":"META-INF/jarjar/lib.jar"}]}"#;
    let toml = b"[[mods]]\nmodId=\"a\"\nversion=\"1\"\n[[dependencies.a]]\nmodId=\"lib\"\ntype=\"required\"\nversionRange=\"[1.0,)\"\n[[dependencies.a]]\nmodId=\"neoforge\"\nversionRange=\"[99,)\"\n[[dependencies.a]]\nmodId=\"mixinextras\"\nversionRange=\"[0.4,)\"\n";
    let r = run(
        &[(
            "a.jar",
            vec![
                ("META-INF/neoforge.mods.toml", toml),
                ("META-INF/jarjar/metadata.json", meta),
                ("META-INF/jarjar/lib.jar", &inner),
            ],
        )],
        "1.21.1",
        "neoforge",
    );
    assert_eq!(r.issues, vec![]);
    // MixinExtras n'est pas intégré à NeoForge avant 1.20.4.
    let r = run(&[("a.jar", vec![("META-INF/neoforge.mods.toml", toml)])], "1.20.1", "neoforge");
    assert!(r.issues.iter().any(|i| i.message.contains("mixinextras")));
}

#[test]
fn breaks_et_conflicts() {
    let a = fab("a", r#","breaks":{"b":"*"},"conflicts":{"c":"<2"}"#);
    let b = fab("b", "");
    let c = fab("c", "");
    let r = run(
        &[
            ("a.jar", vec![("fabric.mod.json", &a)]),
            ("b.jar", vec![("fabric.mod.json", &b)]),
            ("c.jar", vec![("fabric.mod.json", &c)]),
        ],
        "1.21.1",
        "fabric",
    );
    assert_eq!(r.issues.len(), 2);
    assert_eq!(
        (
            r.issues[0].kind.as_str(),
            r.issues[0].severity.as_str(),
            r.issues[0].message.as_str(),
            r.issues[0].related.as_deref()
        ),
        ("incompatible", "error", "Incompatible avec B.", Some("b.jar"))
    );
    assert_eq!((r.issues[1].severity.as_str(), r.issues[1].message.as_str()), ("warning", "Déconseillé avec C."));
}

#[test]
fn forge_incompatible_et_discouraged() {
    let toml = b"[[mods]]\nmodId=\"a\"\n[[dependencies.a]]\nmodId=\"b\"\ntype=\"incompatible\"\n[[dependencies.a]]\nmodId=\"c\"\ntype=\"discouraged\"\n";
    let b = b"[[mods]]\nmodId=\"b\"\ndisplayName=\"Bee\"\nversion=\"1\"\n";
    let c = b"[[mods]]\nmodId=\"c\"\nversion=\"1\"\n";
    let r = run(
        &[
            ("a.jar", vec![("META-INF/mods.toml", toml)]),
            ("b.jar", vec![("META-INF/mods.toml", b)]),
            ("c.jar", vec![("META-INF/mods.toml", c)]),
        ],
        "1.20.1",
        "forge",
    );
    assert_eq!(r.issues.len(), 2);
    assert_eq!(r.issues[0].message, "Incompatible avec Bee.");
    assert_eq!(r.issues[1].severity, "warning");
}

#[test]
fn mauvais_minecraft() {
    let a = fab("a", r#","depends":{"minecraft":"~1.20.1"}"#);
    let r = run(&[("a.jar", vec![("fabric.mod.json", &a)])], "1.21.1", "fabric");
    assert_eq!(r.issues.len(), 1);
    assert_eq!(
        (r.issues[0].kind.as_str(), r.issues[0].message.as_str()),
        ("wrong_minecraft", "Fait pour Minecraft ~1.20.1, ce pack est en 1.21.1.")
    );
    let toml = b"[[mods]]\nmodId=\"n\"\n[[dependencies.n]]\nmodId=\"minecraft\"\nversionRange=\"[1.20.1,1.21)\"\n";
    let r = run(&[("n.jar", vec![("META-INF/neoforge.mods.toml", toml)])], "1.19.2", "neoforge");
    assert_eq!(r.issues[0].message, "Fait pour Minecraft entre 1.20.1 et 1.21 (exclu), ce pack est en 1.19.2.");
    // Borne de la même famille (1.21 / 1.21.1) : NeoForge démarre, rien à signaler.
    let r = run(&[("n.jar", vec![("META-INF/neoforge.mods.toml", toml)])], "1.21.1", "neoforge");
    assert_eq!(r.issues.len(), 0);
    let r = run(&[("n.jar", vec![("META-INF/neoforge.mods.toml", toml)])], "1.20.4", "neoforge");
    assert_eq!(r.issues.len(), 0);
    // snapshot : indécidable, rien.
    let r = run(&[("n.jar", vec![("META-INF/neoforge.mods.toml", toml)])], "24w14a", "neoforge");
    assert_eq!(r.issues.len(), 0);
}

#[test]
fn mauvais_loader_et_multi_loader() {
    let a = fab("a", "");
    let n = b"[[mods]]\nmodId=\"n\"\n";
    let r = run(
        &[("a.jar", vec![("fabric.mod.json", &a)]), ("n.jar", vec![("META-INF/neoforge.mods.toml", n)])],
        "1.21.1",
        "neoforge",
    );
    assert_eq!(r.issues.len(), 1);
    assert_eq!(
        (r.issues[0].file.as_str(), r.issues[0].message.as_str()),
        ("a.jar", "Mod pour Fabric, ce pack utilise NeoForge.")
    );
    let r = run(
        &[("a.jar", vec![("fabric.mod.json", &a)]), ("n.jar", vec![("META-INF/neoforge.mods.toml", n)])],
        "1.21.1",
        "fabric",
    );
    assert_eq!(r.issues[0].message, "Mod pour NeoForge, ce pack utilise Fabric.");
    // Quilt accepte Fabric ; Forge dans NeoForge : jamais signalé.
    let r = run(&[("a.jar", vec![("fabric.mod.json", &a)])], "1.21.1", "quilt");
    assert!(r.issues.is_empty());
    let f = b"[[mods]]\nmodId=\"f\"\n";
    let r = run(&[("f.jar", vec![("META-INF/mods.toml", f)])], "1.20.1", "neoforge");
    assert!(r.issues.is_empty());
    // multi-loader
    let r = run(&[("m.jar", vec![("fabric.mod.json", &a), ("META-INF/neoforge.mods.toml", n)])], "1.21.1", "neoforge");
    assert!(r.issues.is_empty());
    let r = run(&[("m.jar", vec![("fabric.mod.json", &a), ("META-INF/neoforge.mods.toml", n)])], "1.21.1", "fabric");
    assert!(r.issues.is_empty());
}

#[test]
fn multi_loader_suit_le_descripteur_du_loader() {
    // Le descripteur Fabric exige une dépendance absente ; en NeoForge elle ne doit pas être regardée.
    let a = fab("m", r#","depends":{"absent":"*"}"#);
    let n = b"[[mods]]\nmodId=\"m\"\n";
    let r = run(&[("m.jar", vec![("fabric.mod.json", &a), ("META-INF/neoforge.mods.toml", n)])], "1.21.1", "neoforge");
    assert!(r.issues.is_empty());
    let r = run(&[("m.jar", vec![("fabric.mod.json", &a), ("META-INF/neoforge.mods.toml", n)])], "1.21.1", "fabric");
    assert_eq!(r.issues.len(), 1);
}

#[test]
fn doublon() {
    let a1 = fab("same", "");
    let r = run(
        &[("b-new.jar", vec![("fabric.mod.json", &a1)]), ("a-old.jar", vec![("fabric.mod.json", &a1)])],
        "1.21.1",
        "fabric",
    );
    assert_eq!(r.issues.len(), 1);
    assert_eq!(
        (
            r.issues[0].file.as_str(),
            r.issues[0].kind.as_str(),
            r.issues[0].message.as_str(),
            r.issues[0].related.as_deref()
        ),
        ("b-new.jar", "duplicate", "Déjà présent : a-old.jar.", Some("a-old.jar"))
    );
}

#[test]
fn jar_desactive_ignore() {
    let a = fab("a", r#","depends":{"b":"*"}"#);
    let b = fab("b", "");
    // b est désactivé : il ne fournit rien.
    let r = run(
        &[("a.jar", vec![("fabric.mod.json", &a)]), ("b.jar.disabled", vec![("fabric.mod.json", &b)])],
        "1.21.1",
        "fabric",
    );
    assert_eq!(r.checked, 1);
    assert_eq!(r.issues.len(), 1);
    // a désactivé : pas analysé.
    let r = run(&[("a.jar.disabled", vec![("fabric.mod.json", &a)])], "1.21.1", "fabric");
    assert_eq!((r.checked, r.issues.len()), (0, 0));
    // doublon avec un désactivé : rien.
    let r = run(
        &[("a.jar", vec![("fabric.mod.json", &b)]), ("c.jar.disabled", vec![("fabric.mod.json", &b)])],
        "1.21.1",
        "fabric",
    );
    assert!(r.issues.is_empty());
}

#[test]
fn version_du_manifest_et_version_inconnue() {
    let toml = b"[[mods]]\nmodId=\"lib\"\nversion=\"${file.jarVersion}\"\n";
    let user = b"[[mods]]\nmodId=\"a\"\n[[dependencies.a]]\nmodId=\"lib\"\nmandatory=true
versionRange=\"[2.0,)\"\n";
    let mf_new: &[u8] = b"Manifest-Version: 1.0\nImplementation-Version: 2.5\n";
    let r = run(
        &[
            ("a.jar", vec![("META-INF/mods.toml", user)]),
            ("lib.jar", vec![("META-INF/mods.toml", toml), ("META-INF/MANIFEST.MF", mf_new)]),
        ],
        "1.20.1",
        "forge",
    );
    assert!(r.issues.is_empty());
    let mf_old: &[u8] = b"Manifest-Version: 1.0\nImplementation-Version: 1.5\n";
    let r = run(
        &[
            ("a.jar", vec![("META-INF/mods.toml", user)]),
            ("lib.jar", vec![("META-INF/mods.toml", toml), ("META-INF/MANIFEST.MF", mf_old)]),
        ],
        "1.20.1",
        "forge",
    );
    assert_eq!(r.issues.len(), 1);
    // Version inconnue (pas de manifeste) : jamais « trop vieux ».
    let r = run(
        &[("a.jar", vec![("META-INF/mods.toml", user)]), ("lib.jar", vec![("META-INF/mods.toml", toml)])],
        "1.20.1",
        "forge",
    );
    assert!(r.issues.is_empty());
}

#[test]
fn plage_indecidable_ne_dit_rien() {
    let a = fab("a", r#","depends":{"b":">=truc"}"#);
    let b = fab("b", "");
    let r =
        run(&[("a.jar", vec![("fabric.mod.json", &a)]), ("b.jar", vec![("fabric.mod.json", &b)])], "1.21.1", "fabric");
    assert!(r.issues.is_empty());
}

#[test]
fn tri_erreurs_avant_avertissements_et_jars_sans_metadonnees() {
    let a = fab("zzz", r#","conflicts":{"b":"*"}"#);
    let b = fab("b", "");
    let c = fab("c", r#","depends":{"gone":"*"}"#);
    let r = run(
        &[
            ("a.jar", vec![("fabric.mod.json", &a)]),
            ("b.jar", vec![("fabric.mod.json", &b)]),
            ("c.jar", vec![("fabric.mod.json", &c)]),
            ("lib.jar", vec![("x.txt", b"x")]),
        ],
        "1.21.1",
        "fabric",
    );
    assert_eq!(r.checked, 4);
    assert_eq!(r.issues.iter().map(|i| i.severity.as_str()).collect::<Vec<_>>(), vec!["error", "warning"]);
    let r = run(&[("a.jar", vec![("fabric.mod.json", &a)])], "1.21.1", "vanilla");
    assert!(r.issues.is_empty());
}

/// Lecture seule des vraies instances : `cargo test -p cubelink-core --lib -- --ignored --nocapture instances_reelles`.
#[test]
#[ignore]
fn instances_reelles() {
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let root = std::path::PathBuf::from(appdata).join("app.cubelink.launcher").join("instances");
    for e in std::fs::read_dir(&root).unwrap().flatten() {
        let Ok(txt) = std::fs::read_to_string(e.path().join("instance.json")) else { continue };
        let Ok(inst) = serde_json::from_str::<crate::types::Instance>(&txt) else { continue };
        let loader = serde_json::to_value(inst.loader.loader).unwrap();
        let loader = loader.as_str().unwrap();
        let game_dir = e.path().join("minecraft");
        let t = std::time::Instant::now();
        let r = check(&game_dir, &inst.minecraft, loader).unwrap();
        println!(
            "== {} ({} {}) : {} jars, {} issues, {:?}",
            inst.name,
            inst.minecraft,
            loader,
            r.checked,
            r.issues.len(),
            t.elapsed()
        );
        for i in &r.issues {
            println!("   [{}/{}] {} ({}) : {} {:?}", i.severity, i.kind, i.mod_name, i.file, i.message, i.related);
        }
    }
}
