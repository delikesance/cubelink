//! Mise à jour, suppression et arrêt d'une instance.

use super::*;

#[test]
fn update_refuse_nom_et_ram_invalides() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let i = st.instances.create("Base", "1.21.1", vanilla(), 2048).unwrap();
    assert!(st.instances_update(&i.id, Some("a/b".into()), None, None, None, None).is_err());
    assert!(st.instances_update(&i.id, None, Some(10), None, None, None).is_err());
    assert!(st.instances_update("../x", None, None, None, None, None).is_err());
    let u = st
        .instances_update(&i.id, Some("Neuf".into()), Some(3072), Some("java".into()), Some("-Xss2M".into()), None)
        .unwrap();
    assert_eq!(
        (u.name.as_str(), u.ram_mb, u.java_path.as_deref(), u.jvm_args.as_str()),
        ("Neuf", 3072, Some("java"), "-Xss2M")
    );
}

#[test]
fn update_efface_le_java_par_chaine_vide_et_garde_par_none() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let i = st.instances.create("Java", "1.21.1", vanilla(), 2048).unwrap();
    let u = st.instances_update(&i.id, None, None, Some("/usr/lib/jvm/java-17/bin/java".into()), None, None).unwrap();
    assert_eq!(u.java_path.as_deref(), Some("/usr/lib/jvm/java-17/bin/java"));
    // None = champ inchangé (c'est ce que le front envoyait à tort pour « vider »).
    let u = st.instances_update(&i.id, Some("Java 2".into()), None, None, None, None).unwrap();
    assert_eq!(u.java_path.as_deref(), Some("/usr/lib/jvm/java-17/bin/java"));
    // Chaîne vide = effacé, et c'est persisté sur disque.
    let u = st.instances_update(&i.id, None, None, Some(String::new()), None, None).unwrap();
    assert_eq!(u.java_path, None);
    assert_eq!(st.instances.get(&i.id).unwrap().java_path, None);
}

#[test]
fn suppression_refusee_pendant_le_jeu_puis_nettoie() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let i = st.instances.create("Del", "1.21.1", vanilla(), 2048).unwrap();
    std::fs::create_dir_all(st.paths.logs.join(&i.id)).unwrap();
    std::fs::create_dir_all(st.paths.natives.join(&i.id)).unwrap();
    *lock(&st.game) = Some(i.id.clone());
    assert!(st.instances_delete(&i.id).unwrap_err().contains("en cours"));
    assert!(st.instances.get(&i.id).is_ok());
    *lock(&st.game) = None;
    st.instances_delete(&i.id).unwrap();
    assert!(st.instances.get(&i.id).is_err());
    assert!(!st.paths.logs.join(&i.id).exists() && !st.paths.natives.join(&i.id).exists());
}

#[test]
fn kill_sans_jeu_donne_une_erreur_claire() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let e = tauri::async_runtime::block_on(st.instances_kill("abc")).unwrap_err();
    assert!(e.contains("pas en cours"), "{e}");
    assert!(tauri::async_runtime::block_on(st.instances_kill("../x")).is_err());
}

/// Pendant la préparation (`game` pris, pas de processus) : « Annuler le lancement » lève le drapeau au lieu d'échouer.
#[test]
fn kill_pendant_la_preparation_leve_le_drapeau() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *lock(&st.game) = Some("abc".into());
    *lock(&st.launch_cancel) = Some(("abc".into(), flag.clone()));
    // une autre instance n'est pas concernée
    let e = tauri::async_runtime::block_on(st.instances_kill("autre")).unwrap_err();
    assert!(e.contains("pas en cours"), "{e}");
    assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
    tauri::async_runtime::block_on(st.instances_kill("abc")).unwrap();
    assert!(flag.load(std::sync::atomic::Ordering::SeqCst));
    // un second clic reste sans erreur ni nouveau message
    tauri::async_runtime::block_on(st.instances_kill("abc")).unwrap();
    let ev = lock(&events);
    let msgs: Vec<_> = ev.iter().filter(|(n, _)| n == "launch://state").collect();
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert_eq!(msgs[0].1["state"], "preparing");
}
