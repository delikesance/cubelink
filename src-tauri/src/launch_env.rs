//! Linux : variables d'environnement à poser avant la création de la fenêtre (GTK, WebKitGTK, fontconfig).

#[cfg(target_os = "linux")]
use crate::{commands_settings, test_hooks};

/// Linux, pur : le launcher doit-il etre une fenetre X11 (`GDK_BACKEND=x11`) ? Seulement si la Scene peut servir : un serveur
/// X11 joignable (`DISPLAY`), pas de coupe-circuit, Scene permise (hors mode test) et reglage « Jeu integre » actif (lu en
/// dernier, sur le disque). Sinon GTK choisit lui-meme, Wayland natif compris.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_launcher_x11(
    display: bool,
    no_stage: bool,
    stage_allowed: bool,
    embedded_game: impl FnOnce() -> bool,
) -> bool {
    display && !no_stage && stage_allowed && embedded_game()
}

/// Linux : dossier de donnees de l'app, avant que Tauri ne le donne (`app_data_dir` = `$XDG_DATA_HOME` ou
/// `~/.local/share`, puis l'identifiant de l'app). `None` : introuvable.
#[cfg(target_os = "linux")]
pub(crate) fn linux_data_dir(hooks: &test_hooks::Hooks) -> Option<std::path::PathBuf> {
    if let Some(d) = &hooks.data_dir {
        return Some(d.clone());
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))?;
    Some(base.join(IDENTIFIER))
}

/// Identifiant de l'app (`tauri.conf.json`), nom du dossier de donnees.
#[cfg(target_os = "linux")]
pub(crate) const IDENTIFIER: &str = "app.cubelink.launcher";

/// Pose les variables d'environnement propres à Linux, avant la création de la fenêtre.
#[cfg(target_os = "linux")]
pub(crate) fn prepare(hooks: &test_hooks::Hooks, test_mode: bool) {
    force_x11_for_stage(hooks, test_mode);
    disable_dmabuf_on_nvidia();
    mask_colrv1_fonts(hooks);
}

#[cfg(target_os = "linux")]
fn force_x11_for_stage(hooks: &test_hooks::Hooks, test_mode: bool) {
    // Linux : la Scene adopte la fenetre du jeu par X11. Le launcher doit donc etre une fenetre X11 (XWayland sous Wayland) :
    // a poser AVANT la creation de la fenetre (GTK lit la variable a l'initialisation), pendant que le processus n'a qu'un fil.
    // Reglage « Jeu integre » coupe, ou pas de DISPLAY (Wayland pur) : rien n'est force, GTK garde le Wayland natif quand il
    // existe (le reglage s'applique donc au prochain demarrage de Cubelink).
    if linux_launcher_x11(
        std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()),
        std::env::var_os("CUBELINK_NO_STAGE").is_some(),
        !test_mode || std::env::var_os("CUBELINK_STAGE_TEST").is_some(),
        || {
            linux_data_dir(hooks)
                .is_none_or(|root| commands_settings::load_settings(&root.join("settings.json")).embedded_game)
        },
    ) {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

#[cfg(target_os = "linux")]
fn disable_dmabuf_on_nvidia() {
    // WebKitGTK + pilote NVIDIA proprietaire : « Failed to create GBM buffer » (rendu DMABUF) et fenetre vide. Le rendu
    // logiciel des tampons suffit pour l'interface, mais coute sur les autres pilotes : on ne le pose qu'avec NVIDIA.
    // L'utilisateur garde la main en definissant lui-meme la variable.
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
        && std::path::Path::new("/proc/driver/nvidia/version").exists()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

#[cfg(target_os = "linux")]
fn mask_colrv1_fonts(hooks: &test_hooks::Hooks) {
    // AppImage : le WebKitGTK embarque plante sur les polices couleur COLRv1 (emojis des descriptions de mods) : on les lui masque.
    // Aussi avant la creation de la fenetre (fontconfig lit la variable a son initialisation).
    if core_lib::launch_run::wants_no_colrv1_fonts(
        std::env::var("APPDIR").ok().as_deref(),
        std::env::var("FONTCONFIG_FILE").ok().as_deref(),
    ) {
        if let Some(root) = linux_data_dir(hooks) {
            let conf = root.join(core_lib::launch_run::FONTCONFIG_NO_COLRV1);
            let written = std::fs::create_dir_all(&root)
                .and_then(|_| std::fs::write(&conf, core_lib::launch_run::FONTCONFIG_NO_COLRV1_XML));
            match written {
                Ok(()) => std::env::set_var("FONTCONFIG_FILE", &conf),
                // Avant `app_log::init` (le dossier de donnees Tauri n'est connu qu'en `setup`) : stderr, la seule sortie disponible ici.
                Err(e) => eprintln!("[Cubelink] masquage des polices COLRv1 impossible : {e}"),
            }
        }
    }
}
