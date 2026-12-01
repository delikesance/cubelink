//! Arrêt du jeu et fermeture du launcher.

use super::*;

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
