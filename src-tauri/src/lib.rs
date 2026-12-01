mod app_setup;
#[macro_use]
mod commands_list;
pub mod app_log;
pub mod authz;
pub mod background;
pub mod bindings;
pub mod commands_art;
pub mod commands_auth;
pub mod commands_browse;
pub mod commands_friend_refresh;
pub mod commands_friends;
pub mod commands_game;
pub mod commands_hearth;
pub mod commands_hearth_pack;
pub mod commands_hearth_play;
pub mod commands_host;
pub mod commands_identity;
pub mod commands_instances;
pub mod commands_join;
pub mod commands_pack_versions;
pub mod commands_packs;
pub mod commands_settings;
pub mod commands_update;
pub mod deeplink;
pub mod error;
pub mod fs_patient;
pub mod guest_pass;
pub mod hearth;
pub mod hearth_pack_serve;
pub mod host_guests;
pub mod hotkey;
pub mod install;
pub mod invites;
pub mod iroh_backend;
pub mod join_progress;
pub mod last_seen;
#[cfg(any(target_os = "linux", test))]
mod launch_env;
pub mod p2p_backend;
pub mod session_access;
pub mod shutdown;
pub mod stage;
pub mod stage_log;
pub mod state;
pub mod test_hooks;
pub mod trusted_mods;

use std::sync::Arc;
use tauri::Manager;

/// Commandes du mode normal : ce sont elles que décrivent `src/services/bindings.ts` et `docs/contrats.md`.
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new().commands(commands![
        commands_update::update_state,
        commands_update::update_check,
        commands_update::update_download,
        commands_update::update_install,
    ])
}

/// Commandes du mode test (`CUBELINK_TEST_MODE=1`) : sans la mise à jour, avec les crochets de test. Jamais exportées.
fn test_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(commands![test_hooks::test_state, test_hooks::test_cut_guest_connection])
}

/// `test_state` n'existe dans le gestionnaire d'invocation qu'en mode test.
fn select_handler<R: tauri::Runtime>(
    test_mode: bool,
    normal: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
    with_test: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |inv| if test_mode { with_test(inv) } else { normal(inv) }
}

/// Dossier de découverte du mode test : `CUBELINK_TEST_LOOKUP_DIR` (chemin absolu), sinon un dossier fixe propre à
/// l'utilisateur (`XDG_RUNTIME_DIR` sous Linux, privé ; répertoire temporaire de l'utilisateur sous Windows), commun à
/// toutes ses applications de test.
fn test_lookup_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(std::env::temp_dir);
    std::env::var_os("CUBELINK_TEST_LOOKUP_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| base.join("cubelink-test-lookup"))
}

pub(crate) fn iroh_options(h: &test_hooks::Hooks) -> iroh_backend::IrohOptions {
    let mut o = iroh_backend::IrohOptions::default();
    if let Some(s) = h.transfer_idle_secs {
        o.inactivity = std::time::Duration::from_secs(s);
        o.stall_retry = o.stall_retry.min(o.inactivity / 2);
    }
    // Mode test : ne rien ouvrir sur la box de la machine de test (UPnP / NAT-PMP / PCP).
    if h.test_mode {
        o.portmap = false;
        // Rien sur Internet : les applications de test de la machine se trouvent par un dossier partagé.
        o.lookup = p2p_lib::relay::Lookup::Dir(test_lookup_dir());
    }
    o
}

#[cfg(test)]
use launch_env::linux_launcher_x11;
#[cfg(all(target_os = "linux", test))]
use launch_env::IDENTIFIER;

pub fn run() {
    // Charge un éventuel `.env` de dev (ex. CUBELINK_MS_CLIENT_ID). Silencieux si absent ;
    // n'écrase jamais une variable déjà définie dans l'environnement du processus.
    let _ = dotenvy::dotenv();
    let hooks = test_hooks::init().unwrap_or_else(|e| panic!("configuration de test invalide : {e}"));
    let test_mode = hooks.test_mode;
    #[cfg(target_os = "linux")]
    launch_env::prepare(hooks, test_mode);
    let mut builder = tauri::Builder::default();
    // Une seule instance (hors mode test : les E2E lancent plusieurs applications en parallele, chacune son dossier) :
    // relancer Cubelink alors qu'il tourne en fond montre la fenetre existante au lieu d'ouvrir un second noeud P2P.
    if !test_mode {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // Un démarrage de session alors que Cubelink tourne déjà ne fait pas surgir la fenêtre.
            if !background::started_in_background(&args) {
                background::show_main(app);
            }
        }));
    }
    builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![background::BACKGROUND_ARG]),
        ))
        // Lien `cubelink://add/<code>` : après l'instance unique (son option `deep-link` lui passe l'argument d'un second lancement).
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| app_setup::setup(app, hooks, test_mode))
        .invoke_handler(select_handler(test_mode, specta_builder().invoke_handler(), test_builder().invoke_handler()))
        .build(context(test_mode))
        .expect("erreur au lancement de Cubelink")
        .run(move |app, event| on_run_event(app, &event, test_mode));
}

/// Événements de l'application. `ExitRequested` sans code : la dernière fenêtre a été détruite par le système (fin de
/// session sans passer par `CloseRequested`, qui est intercepté et masque la fenêtre). Les serveurs de groupe et le jeu
/// sont alors arrêtés avant de sortir, comme pour un arrêt de la machine. Avec un code (`app.exit` de « Quitter », de la
/// routine d'arrêt ou d'une mise à jour), on laisse sortir : c'est la fin de ces routines, pas une demande à traiter.
/// Mode test : rien n'est intercepté (les E2E ferment l'application par WM_CLOSE).
fn on_run_event(app: &tauri::AppHandle, event: &tauri::RunEvent, test_mode: bool) {
    let tauri::RunEvent::ExitRequested { code: None, api, .. } = event else { return };
    if test_mode {
        return;
    }
    let Some(st) = app.try_state::<Arc<state::AppState>>() else { return };
    api.prevent_exit();
    shutdown::begin_shutdown(app, &st);
}

/// Contexte Tauri. En mode test, les arguments de `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (port CDP du harnais E2E) sont
/// AJOUTES a ceux de la fenetre. Depuis que tauri.conf.json fixe `additionalBrowserArgs`, la variable seule ne suffit plus :
/// en CI, WebView2 n'ouvrait jamais le port de debogage (« CDP indisponible » sur tous les scenarios).
fn context(test_mode: bool) -> tauri::Context<tauri::Wry> {
    let mut ctx = tauri::generate_context!();
    if test_mode {
        let extra = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").ok();
        for w in &mut ctx.config_mut().app.windows {
            w.additional_browser_args = merge_browser_args(w.additional_browser_args.take(), extra.as_deref());
        }
    }
    ctx
}

/// Arguments de la fenetre suivis de ceux de l'environnement (les deux facultatifs, les blancs ignores).
fn merge_browser_args(window: Option<String>, env: Option<&str>) -> Option<String> {
    let parts: Vec<&str> =
        [window.as_deref(), env].into_iter().flatten().map(str::trim).filter(|s| !s.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
mod tests;
