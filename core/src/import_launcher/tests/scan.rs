use super::*;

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
