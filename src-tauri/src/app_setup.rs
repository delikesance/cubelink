//! Initialisation de l'application Tauri (`setup`) : état, fond, zone de jeu, fenêtre principale, réseau P2P.

use std::sync::Arc;

use tauri::{Emitter, Manager};

use crate::{
    app_log, background, commands_update, deeplink, hotkey, iroh_backend, iroh_options, shutdown, state, test_hooks,
};

/// Crée l'état, branche les services de fond puis démarre le réseau.
pub(crate) fn setup(
    app: &mut tauri::App,
    hooks: &'static test_hooks::Hooks,
    test_mode: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let root = match &hooks.data_dir {
        Some(d) => d.clone(),
        None => app.path().app_data_dir()?,
    };
    app_log::init(&root);
    let handle = app.handle().clone();
    let sink: state::EventSink = Arc::new(move |name, payload| {
        // L'état du jeu pilote le raccourci global par appel direct, pas par un événement que le webview pourrait forger.
        if name == "launch://state" {
            hotkey::on_launch_state(&handle, &payload);
        }
        let _ = handle.emit(name, payload);
    });
    // L'état est créé tout de suite avec un backend « en démarrage » ; Iroh démarre en tâche de fond
    // (les commandes réseau attendent sa disponibilité, voir `state::PendingBackend`).
    let pending = Arc::new(state::PendingBackend::new());
    let st = Arc::new(state::AppState::new(&root, sink, pending.clone())?);
    // Agent LAN livré en ressource (`CUBELINK_LAN_AGENT` le remplace, voir commands_instances).
    if let Ok(p) = app.path().resolve("cubelink-lan-agent.jar", tauri::path::BaseDirectory::Resource) {
        if p.is_file() {
            *state::lock(&st.lan_agent) = Some(p);
        }
    }
    app.manage(st.clone());
    deeplink::setup(app, &st, test_mode);
    setup_background(app, &st, test_mode);
    commands_update::setup(app, test_mode);
    hotkey::setup(app.handle(), test_mode);
    setup_main_window(app, &st, test_mode);
    launch_diagnostic(&st, test_mode);
    // Cache du magasin : on recalcule les références depuis les liens durs des instances, puis on supprime les
    // objets délies depuis plus de 3 jours. Une fois par session, longtemps après le démarrage.
    st.store_gc_later(std::time::Duration::from_secs(60), state::STORE_GC_STARTUP_MIN_AGE);
    start_p2p(st, pending, iroh_options(hooks));
    Ok(())
}

/// Fond : icone de notification, démarrage avec la session, arrêt propre, fenêtre masquée au lancement automatique.
fn setup_background(app: &tauri::App, st: &Arc<state::AppState>, test_mode: bool) {
    // Fond : icone de notification (hors mode test : fermer y quitte, comme avant), demarrage avec la session, fenetre
    // masquee tout de suite au lancement automatique.
    if !test_mode {
        background::try_setup_tray(app.handle(), st.clone());
    }
    background::apply_autostart(app.handle());
    // Fin de session de l'OS, SIGTERM : arrêt propre des serveurs de groupe et du jeu (docs/hearth.md § 7.3).
    shutdown::install(app.handle(), st);
    // Sans icone de notification, une fenetre masquee serait introuvable : elle reste alors visible.
    if background::started_in_background(std::env::args()) && background::tray_ok() {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
    }
}

/// Zone de jeu intégrée, puis fenêtre principale : zone, fermeture masquée, relayout au focus.
fn setup_main_window(app: &tauri::App, st: &Arc<state::AppState>, test_mode: bool) {
    // Zone de jeu integree (Windows) : la fenetre du jeu est adoptee dans celle du launcher. Le joueur la coupe par le reglage
    // « Jeu integre » ; CUBELINK_NO_STAGE=1 est un coupe-circuit de developpement (la zone n'est meme pas creee).
    let stage_allowed = !test_mode || std::env::var_os("CUBELINK_STAGE_TEST").is_some();
    if cfg!(any(windows, target_os = "linux")) && stage_allowed {
        st.stage.open_log(&st.paths.logs);
        st.stage.note(&format!("demarrage de Cubelink {}", env!("CARGO_PKG_VERSION")));
    }
    let staged = if std::env::var_os("CUBELINK_NO_STAGE").is_some() {
        st.stage.note("Scene desactivee : CUBELINK_NO_STAGE");
        false
    } else {
        stage_allowed
    };
    if let Some(w) = app.get_webview_window("main") {
        if staged {
            let h = app.handle().clone();
            let sink: state::EventSink = Arc::new(move |name, payload| {
                let _ = h.emit(name, payload);
            });
            st.stage.attach(&w, sink);
        }
        let (st2, h2) = (st.clone(), app.handle().clone());
        w.on_window_event(move |e| {
            // Fermer la fenetre du launcher la masque : Cubelink reste en fond (zone de notification) pour que les
            // amis restent joignables ; « Quitter Cubelink » dans le menu de l'icone sort vraiment. Un jeu de la
            // zone integree est d'abord arrete (regles dans `quit_requested` / `quit_game`, voir `background`) :
            // tue net tant qu'il charge derriere le rideau, ferme proprement (monde enregistre, force apres 60 s)
            // une fois montre au joueur. Un jeu dans sa PROPRE fenetre n'est pas concerne et continue.
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                background::on_close_requested(&h2, &st2);
            }
            // Focus retrouve (retour par Alt+Tab) : l'hote rouvre un jeu en plein ecran que GLFW a reduit en perdant le focus.
            if staged
                && matches!(
                    e,
                    tauri::WindowEvent::Resized(_)
                        | tauri::WindowEvent::Moved(_)
                        | tauri::WindowEvent::ScaleFactorChanged { .. }
                        | tauri::WindowEvent::Focused(true)
                )
            {
                if let Some(w) = h2.get_webview_window("main") {
                    st2.stage.relayout(&w);
                }
            }
        });
    }
}

/// Diagnostic : lance une instance sans clic (CUBELINK_STAGE_AUTOLAUNCH=<id>). Ignore sur une installation normale :
/// il faut le mode test ou CUBELINK_STAGE_DEBUG, pour qu'une variable d'environnement oubliee ne lance jamais un jeu.
fn launch_diagnostic(st: &Arc<state::AppState>, test_mode: bool) {
    let diagnostic = test_mode || std::env::var_os("CUBELINK_STAGE_DEBUG").is_some();
    if let Some(id) = std::env::var("CUBELINK_STAGE_AUTOLAUNCH").ok().filter(|_| diagnostic) {
        let st = st.clone();
        st.stage.note(&format!("diagnostic : lancement automatique de {id}"));
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            if let Err(e) = st.instances_launch(&id).await {
                tracing::error!("lancement automatique : {e}");
            }
        });
    }
}

/// Démarre Iroh en tâche de fond ; les commandes réseau attendent sa disponibilité.
fn start_p2p(st: Arc<state::AppState>, pending: Arc<state::PendingBackend>, opts: iroh_backend::IrohOptions) {
    tauri::async_runtime::spawn(async move {
        match iroh_backend::IrohBackend::start(&st, opts).await {
            Ok(be) => {
                st.set_backend(be.clone());
                pending.ready(be);
            }
            Err(e) => {
                tracing::error!("démarrage du réseau P2P impossible : {e}");
                pending.failed(e);
            }
        }
    });
}
