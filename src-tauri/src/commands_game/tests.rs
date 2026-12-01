use super::*;
use crate::state::test_support::test_state;
use core_lib::types::{Loader, LoaderSpec};

fn vanilla() -> LoaderSpec {
    LoaderSpec { loader: Loader::Vanilla, version: String::new() }
}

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

#[test]
fn logs_fin_de_fichier_coupee_sur_une_ligne() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(st.instances_logs("abc").unwrap(), "");
    let ld = st.paths.logs.join("abc");
    std::fs::create_dir_all(&ld).unwrap();
    std::fs::write(ld.join("latest.log"), "un\ndeux\ntrois\n").unwrap();
    assert_eq!(st.instances_logs("abc").unwrap(), "un\ndeux\ntrois\n");
    let big: String = (0..80_000).map(|n| format!("ligne {n}\n")).collect();
    assert!(big.len() as u64 > MAX_LOG_BYTES);
    std::fs::write(ld.join("latest.log"), &big).unwrap();
    let t = st.instances_logs("abc").unwrap();
    assert!(t.len() as u64 <= MAX_LOG_BYTES);
    assert!(t.starts_with("ligne ") && t.ends_with("ligne 79999\n"));
    let first: u64 = t.lines().next().unwrap()[6..].parse().unwrap();
    assert!(big.contains(&format!("ligne {}\n", first - 1)), "début coupé proprement");
}

fn login(st: &AppState) {
    st.auth_offline_login("Joueur").unwrap();
}

#[tokio::test]
async fn stop_game_and_wait_attend_la_liberation_du_verrou() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    st.stop_game_and_wait(Duration::from_millis(100)).await.unwrap();
    *lock(&st.game) = Some("x".into());
    let s2 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        *lock(&s2.game) = None;
    });
    st.stop_game_and_wait(Duration::from_secs(5)).await.unwrap();
    assert!(lock(&st.game).is_none());
    // Verrou jamais libéré : délai dépassé, message clair.
    *lock(&st.game) = Some("y".into());
    let e = st.stop_game_and_wait(Duration::from_millis(300)).await.unwrap_err();
    assert!(e.contains("ne se ferme pas"), "{e}");
}

/// Fermeture du launcher et changement de modpack selon que le jeu a deja ete montre au joueur : faux hote (vraie machine du
/// rideau) et un processus temoin inoffensif a la place de java.
mod quit {
    use super::*;
    use crate::stage::fake::{play, FakeHost};
    use core_lib::launch_args::LaunchCommand;
    use core_lib::launch_run::{self, RunningGame};
    use std::path::Path;

    /// Commande du processus temoin : dort 30 s sans rien faire.
    #[cfg(windows)]
    fn witness(cwd: std::path::PathBuf) -> LaunchCommand {
        LaunchCommand::new("cmd".into(), vec!["/C".into(), "ping -n 30 127.0.0.1 >nul".into()], cwd)
    }
    #[cfg(not(windows))]
    fn witness(cwd: std::path::PathBuf) -> LaunchCommand {
        LaunchCommand::new("sleep".into(), vec!["30".into()], cwd)
    }

    /// Processus temoin (30 s) tenu comme le jeu en cours ; une tache joue le role de la tache de jeu (fin du processus :
    /// fin annoncee a la Scene, verrou libere).
    async fn fake_game(st: &Arc<AppState>, dir: &Path) -> Arc<RunningGame> {
        let cwd = dir.join("jeu");
        std::fs::create_dir_all(&cwd).unwrap();
        let cmd = witness(cwd);
        let game = Arc::new(launch_run::spawn(&cmd, &dir.join("journal-jeu")).await.unwrap());
        *lock(&st.game) = Some("jeu".into());
        *lock(&st.game_handle) = Some(("jeu".into(), game.clone()));
        let (st2, g2) = (st.clone(), game.clone());
        tokio::spawn(async move {
            g2.wait().await;
            st2.stage.run_finished();
            *lock(&st2.game_handle) = None;
            *lock(&st2.game) = None;
        });
        game
    }

    fn setup(dir: &Path) -> (Arc<AppState>, FakeHost) {
        let (st, _) = test_state(dir);
        let fake = FakeHost::new();
        fake.install(&st.stage);
        st.stage.open_log(dir);
        (st, fake)
    }

    fn log(st: &AppState, dir: &Path) -> String {
        st.stage.flush_log();
        std::fs::read_to_string(dir.join(crate::stage_log::FILE_NAME)).unwrap_or_default()
    }

    /// Le jeu charge derriere le rideau (processus cree, fenetre adoptee ou non, jamais revele).
    async fn loading(st: &Arc<AppState>, fake: &FakeHost, dir: &Path) -> Arc<RunningGame> {
        let p = Path::new("x");
        st.stage.begin("Jeu", p, p);
        let game = fake_game(st, dir).await;
        st.stage.watch(game.pid);
        fake.run(4_600);
        assert!(fake.flow().curtain_on() && !st.stage.revealed());
        game
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fermeture_pendant_le_chargement_tue_le_jeu_tout_de_suite_sans_reveler() {
        let dir = tempfile::tempdir().unwrap();
        let (st, fake) = setup(dir.path());
        loading(&st, &fake, dir.path()).await;
        assert!(st.quit_requested(), "un jeu charge : la fenetre attend son arret");
        let t = std::time::Instant::now();
        st.quit_game(Duration::from_secs(60)).await;
        assert!(
            t.elapsed() < Duration::from_secs(8),
            "arret immediat, pas l'echeance de fermeture propre : {:?}",
            t.elapsed()
        );
        assert!(lock(&st.game).is_none(), "le processus est termine");
        assert_eq!(fake.count("request_close"), 0, "aucune demande de fermeture a un jeu sans fenetre");
        assert_eq!(fake.count("reveal"), 0);
        let text = log(&st, dir.path());
        assert!(
            text.contains("fermeture du launcher pendant le chargement du jeu : jeu jeu arrete tout de suite"),
            "{text}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn plus_aucun_reveal_apres_la_demande_de_fermeture() {
        let dir = tempfile::tempdir().unwrap();
        let (st, fake) = setup(dir.path());
        let game = loading(&st, &fake, dir.path()).await;
        fake.window_shown();
        assert!(st.quit_requested());
        // la tache de jeu constate que le jeu est pret juste apres la demande : le rideau ne doit pas s'ouvrir
        st.stage.reveal();
        assert_eq!(fake.count("reveal"), 0);
        fake.run(10_000);
        assert!(fake.flow().curtain_on(), "{:?}", fake.flow());
        assert!(!st.stage.revealed());
        game.kill_now().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fermeture_apres_reveal_fermeture_propre_puis_arret_force_consigne() {
        let dir = tempfile::tempdir().unwrap();
        let (st, fake) = setup(dir.path());
        play(&st.stage, &fake);
        assert!(st.stage.revealed());
        fake_game(&st, dir.path()).await;
        assert!(st.quit_requested());
        // le temoin ignore la demande de fermeture : echeance (ici 1 s) puis arret force
        st.quit_game(Duration::from_secs(1)).await;
        assert_eq!(fake.count("request_close"), 1, "jeu revele : fermeture propre d'abord");
        assert!(lock(&st.game).is_none(), "le processus est termine");
        let text = log(&st, dir.path());
        assert!(text.contains("fermeture propre du jeu rattache"), "{text}");
        assert!(text.contains("ne s'est pas ferme en 1 s, arret force"), "{text}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fermeture_propre_reussie_sans_arret_force() {
        let dir = tempfile::tempdir().unwrap();
        let (st, fake) = setup(dir.path());
        play(&st.stage, &fake);
        let game = fake_game(&st, dir.path()).await;
        assert!(st.quit_requested());
        // le jeu obeit a la demande de fermeture (ici : il se termine pendant l'attente)
        let g2 = game.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            g2.kill_now().await;
        });
        st.quit_game(Duration::from_secs(30)).await;
        assert_eq!(fake.count("request_close"), 1);
        assert!(!log(&st, dir.path()).contains("arret force"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fermeture_sans_jeu_a_arreter_le_launcher_sort_tout_de_suite() {
        let dir = tempfile::tempdir().unwrap();
        // aucun jeu
        let (st, _fake) = setup(dir.path());
        assert!(!st.quit_requested());
        // preparation dans la Scene : rideau ferme, aucun processus
        let (st, fake) = setup(dir.path());
        let p = Path::new("x");
        st.stage.begin("Jeu", p, p);
        *lock(&st.game) = Some("jeu".into());
        assert!(!st.quit_requested());
        assert!(st.quit.quitting() && st.quit.enter_spawn().is_none(), "et aucun java ne demarrera");
        assert_eq!(fake.count("request_close"), 0);
        // jeu dans sa propre fenetre (hors Scene) : il continue sans le launcher
        let (st, fake) = setup(dir.path());
        let game = fake_game(&st, dir.path()).await;
        assert!(!st.quit_requested());
        st.quit_game(Duration::from_secs(1)).await;
        assert!(lock(&st.game).is_some(), "le jeu hors Scene n'est pas touche");
        assert!(fake.calls().is_empty());
        game.kill_now().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn changement_de_modpack_pendant_le_chargement_tue_le_jeu_et_garde_le_rideau() {
        let dir = tempfile::tempdir().unwrap();
        let (st, fake) = setup(dir.path());
        loading(&st, &fake, dir.path()).await;
        let t = std::time::Instant::now();
        st.close_game_for_switch("Suivant").await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
        assert_eq!(fake.count("request_close"), 0);
        assert_eq!(fake.count("begin_close"), 1);
        assert!(fake.curtain_stuck(), "rideau ferme en attendant le jeu suivant");
        // le jeu suivant se lance et s'ouvre normalement
        play(&st.stage, &fake);
        // ou n'a pas lieu : retour au launcher
        st.stage.run_finished();
        assert!(!fake.curtain_stuck());
    }
}

#[tokio::test]
async fn game_switch_verifie_avant_de_fermer_le_jeu() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    *lock(&st.game) = Some("ancien".into());
    assert!(st.game_switch("../x").await.is_err());
    assert!(st.game_switch("inconnue").await.is_err());
    let inst = st.instances.create("Neuf", "1.21.1", vanilla(), 2048).unwrap();
    // Pas connecté : refus, le jeu en cours n'est pas touché.
    let e = st.game_switch(&inst.id).await.unwrap_err();
    assert!(e.contains("connectez-vous"), "{e}");
    assert_eq!(lock(&st.game).as_deref(), Some("ancien"));
}

#[tokio::test(flavor = "multi_thread")]
async fn game_switch_attend_la_fin_du_jeu_puis_lance_la_nouvelle_instance() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    login(&st);
    let inst = st.instances.create("Neuf", "1.21.1", vanilla(), 2048).unwrap();
    *lock(&st.game) = Some("ancien".into());
    let s2 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        *lock(&s2.game) = None;
    });
    st.game_switch(&inst.id).await.unwrap();
    // Le nouveau jeu a pris le verrou et annonce sa préparation.
    let seen = lock(&events).iter().any(|(n, v)| n == "launch://state" && v["id"] == inst.id.as_str());
    let holds = lock(&st.game).as_deref() == Some(inst.id.as_str());
    assert!(seen || holds, "lancement de la nouvelle instance");
}

#[tokio::test]
async fn game_join_friend_refus_avant_de_fermer_le_jeu() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    *lock(&st.game) = Some("ancien".into());
    let key = "d".repeat(64);
    assert!(st.game_join_friend("zz", None).await.unwrap_err().contains("inconnu"));
    st.friends
        .add_friend(&core_lib::types::Friend {
            public_key: key.clone(),
            name: "Bob".into(),
            trust: core_lib::types::TrustLevel::Ask,
            added_at: 1,
        })
        .unwrap();
    assert!(st.game_join_friend(&key, Some("../x")).await.is_err());
    assert!(st.game_join_friend(&key, Some("inconnue")).await.is_err());
    assert!(st.game_join_friend(&key, None).await.unwrap_err().contains("connectez-vous"));
    login(&st);
    // Réseau indisponible : le plan échoue, le jeu en cours reste en place.
    assert!(st.game_join_friend(&key, None).await.is_err());
    assert_eq!(lock(&st.game).as_deref(), Some("ancien"));
}

/// #208 : `game_join_friend` honore « Installer ses mods sans me demander » pour les jars, pas pour les scripts.
#[tokio::test]
async fn game_join_friend_honore_la_confiance_pour_les_jars() {
    use crate::commands_join::tests::{consent_manifest, ConsentBackend};
    use core_lib::types::TrustLevel;
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    login(&st);
    let (ask, always) = ("d".repeat(64), "e".repeat(64));
    for (key, trust) in [(&ask, TrustLevel::Ask), (&always, TrustLevel::Always)] {
        st.friends
            .add_friend(&core_lib::types::Friend { public_key: key.clone(), name: "Bob".into(), trust, added_at: 1 })
            .unwrap();
    }
    let mut jar_only = consent_manifest();
    jar_only.files.retain(|f| !f.path.starts_with("kubejs/"));
    let backend = Arc::new(ConsentBackend(std::sync::Mutex::new(jar_only)));
    st.set_backend(backend.clone());
    // Ami « demander » : le jar non vérifié bloque le départ.
    let e = st.game_join_friend(&ask, None).await.unwrap_err();
    assert!(e.contains("accord"), "{e}");
    // Ami de confiance : l'accord n'est plus en cause (l'hôte simulé n'envoie rien, la préparation échoue plus loin).
    let e = st.game_join_friend(&always, None).await.unwrap_err();
    assert!(!e.contains("accord") && e.contains("préparation"), "{e}");
    // Avec un script KubeJS, même l'ami de confiance fait échouer le départ.
    *backend.0.lock().unwrap() = consent_manifest();
    let e = st.game_join_friend(&always, None).await.unwrap_err();
    assert!(e.contains("accord"), "{e}");
}

#[test]
fn lots_de_logs() {
    let mut b = LogBatcher::default();
    assert!(b.take().is_none());
    b.push("a");
    b.push("b");
    assert_eq!(b.take().as_deref(), Some("a\nb"));
    for n in 0..(MAX_BATCH_LINES + 10) {
        b.push(&n.to_string());
    }
    let t = b.take().unwrap();
    assert_eq!(t.lines().count(), MAX_BATCH_LINES);
    assert!(t.starts_with("10\n"));
}
