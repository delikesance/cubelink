//! Tests de `instance`.

use super::args::split_jvm_args;
use super::ram::{auto_ram_mb, effective_ram_mb, hearth_server_ram_mb};
use super::*;
use crate::types::Loader;

pub(super) fn spec() -> LoaderSpec {
    LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() }
}

#[test]
fn accueil_accessibilite_desactive_avant_de_rejoindre() {
    let d = tempfile::tempdir().unwrap();
    let gd = d.path().join("minecraft");
    // Dossier neuf : le fichier est créé avec la seule option.
    skip_accessibility_onboarding(&gd).unwrap();
    assert_eq!(fs::read_to_string(gd.join("options.txt")).unwrap(), "onboardAccessibility:false\n");
    // Réglages existants : seule la ligne d'accueil change, le reste est gardé.
    fs::write(gd.join("options.txt"), "fov:90\nonboardAccessibility:true\nlang:fr_fr\n").unwrap();
    skip_accessibility_onboarding(&gd).unwrap();
    assert_eq!(fs::read_to_string(gd.join("options.txt")).unwrap(), "fov:90\nonboardAccessibility:false\nlang:fr_fr\n");
    fs::write(gd.join("options.txt"), "fov:90\n").unwrap();
    skip_accessibility_onboarding(&gd).unwrap();
    assert_eq!(fs::read_to_string(gd.join("options.txt")).unwrap(), "fov:90\nonboardAccessibility:false\n");
}

pub(super) fn store() -> (tempfile::TempDir, InstanceStore) {
    let t = tempfile::tempdir().unwrap();
    let s = InstanceStore::new(t.path().join("instances"));
    (t, s)
}

#[test]
fn roundtrip() {
    let (_t, s) = store();
    let i = s.create("Create: Aeronautics".replace(':', "").as_str(), "1.21.1", spec(), 4096).unwrap();
    assert_eq!(i.id, "create-aeronautics");
    assert_eq!(s.get(&i.id).unwrap(), i);
    assert_eq!(s.list(), vec![i.clone()]);
    assert!(s.game_dir(&i.id).unwrap().is_dir());
    assert_eq!(s.kind(&i.id).unwrap(), InstanceKind::Own);
    assert!(s.created_at(&i.id).unwrap() > 0);
    let g = s.create_with_kind("Copain", "1.21.1", spec(), 2048, InstanceKind::Guest).unwrap();
    assert_eq!(s.kind(&g.id).unwrap(), InstanceKind::Guest);
}

#[test]
fn unique_ids() {
    let (_t, s) = store();
    let a = s.create("Mon Pack", "1.21.1", spec(), 2048).unwrap();
    let b = s.create("mon pack", "1.21.1", spec(), 2048).unwrap();
    let c = s.create("Mon  Pack!", "1.21.1", spec(), 2048).unwrap();
    assert_eq!((a.id.as_str(), b.id.as_str(), c.id.as_str()), ("mon-pack", "mon-pack-2", "mon-pack-3"));
}

#[test]
fn invalid_names() {
    let (_t, s) = store();
    let long = "a".repeat(65);
    for bad in [
        "",
        "   ",
        long.as_str(),
        "a/b",
        "a\\b",
        "a:b",
        "a*b",
        "a?b",
        "a<b",
        "a|b",
        "a\"b",
        "a\u{0}b",
        "nom.",
        "CON",
        "nul",
        "Com1",
        "lpt9",
        "con.txt",
    ] {
        assert!(matches!(s.create(bad, "1.21.1", spec(), 2048), Err(Error::Invalid(_))), "{bad:?}");
    }
    assert!(s.create(&"a".repeat(64), "1.21.1", spec(), 2048).is_ok());
    assert!(s.create("Console", "1.21.1", spec(), 2048).is_ok());
    assert!(s.create("日本語", "1.21.1", spec(), 2048).unwrap().id == "instance");
    assert!(s.create("ok", "1.21.1", spec(), 100).is_err());
    assert!(s.list().len() == 3);
}

#[test]
fn list_skips_corrupted() {
    let (_t, s) = store();
    let good = s.create("Bon", "1.21.1", spec(), 2048).unwrap();
    fs::create_dir_all(s.root().join("vide")).unwrap();
    fs::create_dir_all(s.root().join("casse")).unwrap();
    fs::write(s.root().join("casse").join(META_FILE), b"{ pas du json").unwrap();
    fs::write(s.root().join("fichier.txt"), b"x").unwrap();
    let (ok, skipped) = s.list_with_issues();
    assert_eq!(ok, vec![good.clone()]);
    let names: Vec<_> = skipped.iter().map(|k| k.dir_name.as_str()).collect();
    assert_eq!(names, vec!["casse", "vide"]);
    assert_eq!(s.list(), vec![good]);
}

#[test]
fn delete_rules() {
    let (t, s) = store();
    let i = s.create("A supprimer", "1.21.1", spec(), 2048).unwrap();
    let outside = t.path().join("dehors");
    fs::create_dir_all(&outside).unwrap();
    for bad in ["..", "../dehors", "a/b", "a\\b", "", ".", outside.to_str().unwrap()] {
        assert!(matches!(s.delete(bad), Err(Error::Invalid(_))), "{bad:?}");
    }
    assert!(outside.exists());
    assert!(matches!(s.delete("inconnu"), Err(Error::NotFound(_))));
    s.delete(&i.id).unwrap();
    assert!(s.list().is_empty());
    assert!(!s.root().join(&i.id).exists());
    assert!(s.game_dir("../x").is_err());
}

#[test]
fn mod_count_is_live() {
    let (_t, s) = store();
    let i = s.create("Mods", "1.21.1", spec(), 2048).unwrap();
    assert_eq!(s.mod_count(&i.id).unwrap(), 0);
    let mods = s.game_dir(&i.id).unwrap().join("mods");
    fs::create_dir_all(&mods).unwrap();
    for f in ["a.jar", "b.JAR", "c.txt", "d.jar.disabled"] {
        fs::write(mods.join(f), b"x").unwrap();
    }
    fs::create_dir(mods.join("sous.jar")).unwrap();
    assert_eq!(s.mod_count(&i.id).unwrap(), 2);
    assert_eq!(s.get(&i.id).unwrap().mod_count, 2);
    assert_eq!(s.list()[0].mod_count, 2);
}

#[test]
fn update_ram_bounds() {
    let (_t, s) = store();
    let i = s.create("Ram", "1.21.1", spec(), 2048).unwrap();
    assert_eq!(s.update_ram(&i.id, 8192).unwrap().ram_mb, 8192);
    assert_eq!(s.get(&i.id).unwrap().ram_mb, 8192);
    assert!(s.update_ram(&i.id, 511).is_err());
    assert!(s.update_ram(&i.id, 65537).is_err());
    assert!(s.update_ram(&i.id, 512).is_ok());
    assert!(s.update_ram(&i.id, 65536).is_ok());
    assert!(matches!(s.update_ram("nope", 1024), Err(Error::NotFound(_))));
    assert_eq!(s.get(&i.id).unwrap().ram_mb, 65536);
}

#[test]
fn ram_par_defaut_suit_la_valeur_globale() {
    let d = tempfile::tempdir().unwrap();
    let s = InstanceStore::new(d.path().to_path_buf());
    let i = s
        .create("Défaut", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, RAM_DEFAULT)
        .unwrap();
    assert_eq!(i.ram_mb, RAM_DEFAULT);
    assert_eq!(effective_ram_mb(i.ram_mb, 10240, 0, Some(32768)), 10240);
    // Valeur propre à l'instance, puis retour au défaut.
    assert_eq!(effective_ram_mb(s.update_ram(&i.id, 6144).unwrap().ram_mb, 10240, 0, Some(32768)), 6144);
    assert_eq!(s.update(&i.id, None, Some(RAM_DEFAULT), None, None, None).unwrap().ram_mb, RAM_DEFAULT);
    assert!(s.update_ram(&i.id, 100).is_err());
}

#[test]
fn ram_auto_paliers_selon_les_mods() {
    let big = Some(64 * 1024);
    assert_eq!(auto_ram_mb(0, big), 2048);
    assert_eq!(auto_ram_mb(1, big), 4096);
    assert_eq!(auto_ram_mb(50, big), 4096);
    assert_eq!(auto_ram_mb(99, big), 4096);
    assert_eq!(auto_ram_mb(100, big), 6144);
    assert_eq!(auto_ram_mb(150, big), 6144);
    assert_eq!(auto_ram_mb(249, big), 6144);
    assert_eq!(auto_ram_mb(250, big), 8192);
    assert_eq!(auto_ram_mb(400, big), 8192);
}

#[test]
fn ram_auto_plafonnee_par_le_pc() {
    // RAM physique moins 4 Go.
    assert_eq!(auto_ram_mb(400, Some(8 * 1024)), 4096);
    assert_eq!(auto_ram_mb(400, Some(12 * 1024)), 8192);
    assert_eq!(auto_ram_mb(150, Some(16 * 1024)), 6144);
    assert_eq!(auto_ram_mb(50, Some(6 * 1024)), 2048);
    // Plancher 1 Go : un PC de 4 Go ou moins ne descend pas plus bas, même sans aucun mod.
    assert_eq!(auto_ram_mb(0, Some(4 * 1024)), 1024);
    assert_eq!(auto_ram_mb(400, Some(5 * 1024)), 1024);
    assert_eq!(auto_ram_mb(400, Some(2 * 1024)), 1024);
    assert_eq!(auto_ram_mb(400, Some(0)), 1024);
    // RAM inconnue : pas de plafond.
    assert_eq!(auto_ram_mb(400, None), 8192);
    assert_eq!(auto_ram_mb(0, None), 2048);
}

#[test]
fn ram_auto_arrondie_a_256_mo() {
    // 7,3 Go physiques : 3,3 Go de plafond, arrondis au multiple de 256 inférieur.
    let v = auto_ram_mb(400, Some(7 * 1024 + 300));
    assert_eq!(v % 256, 0);
    assert_eq!(v, 3328);
    for p in (0..40_000u64).step_by(137) {
        for m in [0, 1, 120, 300] {
            let v = auto_ram_mb(m, Some(p));
            assert!(v.is_multiple_of(256) && (1024..=8192).contains(&v), "{m} mods, {p} Mo : {v}");
        }
    }
}

#[test]
fn serveur_hearth_cede_de_la_ram_au_client_de_l_hote() {
    // 16 Go, client 8 Go : le serveur ne garde que 16 - 8 - 3 = 5 Go (jamais 8 + 8 sur 16).
    assert_eq!(hearth_server_ram_mb(8192, 8192, Some(16384)), 5120);
    // Gros PC : borné à 8 Go.
    assert_eq!(hearth_server_ram_mb(12288, 8192, Some(65536)), 8192);
    // Petit PC : plancher 1 Go ; RAM illisible : pas de réduction, mais borné 1 à 8 Go.
    assert_eq!(hearth_server_ram_mb(4096, 4096, Some(8192)), 1024);
    assert_eq!(hearth_server_ram_mb(16384, 16384, None), 8192);
    assert_eq!(hearth_server_ram_mb(512, 512, None), 1024);
}

#[test]
fn ram_effective_instance_puis_global_puis_auto() {
    let p = Some(32 * 1024);
    // L'instance gagne, puis le réglage global manuel ; global « Automatique » : calcul sur les mods.
    assert_eq!(effective_ram_mb(3072, 10240, 300, p), 3072);
    assert_eq!(effective_ram_mb(RAM_DEFAULT, 10240, 300, p), 10240);
    assert_eq!(effective_ram_mb(RAM_DEFAULT, RAM_AUTO, 300, p), 8192);
    assert_eq!(effective_ram_mb(RAM_DEFAULT, RAM_AUTO, 0, p), 2048);
    assert_eq!(effective_ram_mb(RAM_DEFAULT, RAM_AUTO, 300, Some(8 * 1024)), 4096);
    assert_eq!(effective_ram_mb(2048, RAM_AUTO, 300, p), 2048);
}

#[test]
fn update_fields() {
    let (_t, s) = store();
    let i = s.create("Avant", "1.21.1", spec(), 2048).unwrap();
    let u = s
        .update(&i.id, Some("  Après "), Some(4096), Some(" /opt/java/bin/java "), Some(" -Xss1M  -Dfoo=bar "), None)
        .unwrap();
    assert_eq!((u.name.as_str(), u.ram_mb, u.id.as_str()), ("Après", 4096, i.id.as_str()));
    assert_eq!(u.java_path.as_deref(), Some("/opt/java/bin/java"));
    assert_eq!(split_jvm_args(&u.jvm_args), vec!["-Xss1M", "-Dfoo=bar"]);
    assert_eq!(s.get(&i.id).unwrap(), u);
    // Champs absents : inchangés ; chaîne vide : effacé.
    let u2 = s.update(&i.id, None, None, Some(""), None, None).unwrap();
    let w = s.update(&i.id, None, None, None, None, Some("  gamemoderun  mangohud ")).unwrap();
    assert_eq!(w.wrapper, "gamemoderun  mangohud");
    assert_eq!(s.update(&i.id, None, None, None, None, Some("")).unwrap().wrapper, "");
    assert_eq!(u2.java_path, None);
    assert_eq!(u2.name, "Après");
    assert_eq!(u2.jvm_args, "-Xss1M  -Dfoo=bar");
}

#[test]
fn update_rejects_invalid_without_writing() {
    let (_t, s) = store();
    let i = s.create("Stable", "1.21.1", spec(), 2048).unwrap();
    assert!(matches!(s.update(&i.id, Some("a/b"), None, None, None, None), Err(Error::Invalid(_))));
    assert!(matches!(s.update(&i.id, Some(""), None, None, None, None), Err(Error::Invalid(_))));
    // Nom valide mais RAM invalide : rien ne doit être écrit.
    assert!(s.update(&i.id, Some("Autre"), Some(100), None, None, None).is_err());
    assert!(s
        .update(
            &i.id,
            None,
            None,
            None,
            Some(
                "-Da
b"
            ),
            None
        )
        .is_err());
    assert!(s.update(&i.id, None, None, None, None, Some("prime-run\u{7}")).is_err());
    assert!(s.update(&i.id, None, None, None, Some(&"x".repeat(3000)), None).is_err());
    assert!(s.update(&i.id, None, None, Some("a b"), None, None).is_err());
    assert_eq!(s.get(&i.id).unwrap(), i);
    assert!(matches!(s.update("nope", Some("x"), None, None, None, None), Err(Error::NotFound(_))));
}

#[test]
fn legacy_instance_json_still_loads() {
    let (_t, s) = store();
    let dir = s.root().join("vieux");
    fs::create_dir_all(dir.join(GAME_DIR)).unwrap();
    fs::write(
        dir.join(META_FILE),
        br#"{"id":"vieux","name":"Vieux","minecraft":"1.20.1","loader":{"loader":"fabric","version":"0.15"},"ram_mb":3072,"mod_count":0,"created_at":5}"#,
    )
    .unwrap();
    let i = s.get("vieux").unwrap();
    assert_eq!((i.java_path, i.jvm_args.as_str(), i.ram_mb), (None, "", 3072));
    assert_eq!(i.art, None);
    assert_eq!(i.pack, None);
    assert_eq!(s.update("vieux", None, None, None, Some("-Xmx1G"), None).unwrap().jvm_args, "-Xmx1G");
}

#[test]
fn set_pack_persists_and_survives_other_writes() {
    let (_t, s) = store();
    let i = s.create("Pack", "1.21.1", spec(), 2048).unwrap();
    assert_eq!(i.pack, None);
    let pack = PackOrigin { source: "modrinth".into(), project_id: "PROJ".into(), version_id: "VER".into() };
    assert_eq!(s.set_pack(&i.id, Some(pack.clone())).unwrap().pack, Some(pack.clone()));
    // Les écritures voisines de instance.json ne perdent pas l'origine.
    s.update_ram(&i.id, 4096).unwrap();
    s.update(&i.id, Some("Renommé"), None, None, None, None).unwrap();
    let art = InstanceArt {
        source: "modrinth".into(),
        project_id: "PROJ".into(),
        title: "T".into(),
        author: "a".into(),
        summary: "s".into(),
        color: None,
        icon: None,
        screenshots: vec![],
        page_url: None,
    };
    s.set_art(&i.id, Some(art)).unwrap();
    // Relecture sur le disque.
    let raw = fs::read_to_string(s.root().join(&i.id).join(META_FILE)).unwrap();
    assert!(raw.contains("\"project_id\": \"PROJ\"") && raw.contains("\"version_id\": \"VER\""), "{raw}");
    let again = s.get(&i.id).unwrap();
    assert_eq!((again.pack.clone(), again.ram_mb), (Some(pack), 4096));
    assert_eq!(s.set_pack(&i.id, None).unwrap().pack, None);
    assert!(matches!(s.set_pack("nope", None), Err(Error::NotFound(_))));
}

#[test]
fn art_roundtrip_and_delete_removes_art_dir() {
    let (_t, s) = store();
    let i = s.create("Art", "1.21.1", spec(), 2048).unwrap();
    assert_eq!(i.art, None);
    let art = InstanceArt {
        source: "modrinth".into(),
        project_id: "P".into(),
        title: "T".into(),
        author: "a".into(),
        summary: "s".into(),
        color: Some("#aabbcc".into()),
        icon: Some("icon.png".into()),
        screenshots: vec!["shot-1.png".into()],
        page_url: None,
    };
    let u = s.set_art(&i.id, Some(art.clone())).unwrap();
    assert_eq!(u.art, Some(art.clone()));
    assert_eq!(s.get(&i.id).unwrap().art, Some(art));
    let dir = s.art_dir(&i.id).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("icon.png"), b"x").unwrap();
    s.delete(&i.id).unwrap();
    assert!(!dir.exists());
    assert!(s.art_dir("../x").is_err());
}

#[test]
fn atomic_write() {
    let (_t, s) = store();
    let i = s.create("Atomique", "1.21.1", spec(), 2048).unwrap();
    let dir = s.root().join(&i.id);
    // Un tmp périmé (crash précédent) ne perturbe ni la lecture ni l'écriture suivante.
    fs::write(dir.join(META_TMP), b"garbage").unwrap();
    assert_eq!(s.get(&i.id).unwrap(), i);
    s.update_ram(&i.id, 4096).unwrap();
    assert!(!dir.join(META_TMP).exists());
    let v: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(META_FILE)).unwrap()).unwrap();
    assert_eq!(v["ram_mb"], 4096);
    assert_eq!(v["kind"], "own");
    assert!(v["created_at"].as_i64().unwrap() > 0);
    assert_eq!(v["loader"]["loader"], "neoforge");
}
