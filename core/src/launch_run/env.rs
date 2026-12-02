//! Environnement du jeu sous Linux (nettoyage, fontconfig, X11).

#[cfg(target_os = "linux")]
use super::*;

/// Linux : le jeu ne doit pas hériter de l'environnement du launcher (webview GTK, AppImage), qui perturbe LWJGL/GLFW.
/// On retire ce qui est propre au launcher ; `LD_LIBRARY_PATH` et `LD_PRELOAD` sont conservés hors dossiers de l'AppImage
/// (le premier donne l'accès aux pilotes GL sous NixOS, le second porte les outils du joueur : MangoHud, gamemode...), et le
/// dossier des pilotes NixOS est ajouté s'il existe.
#[cfg(target_os = "linux")]
pub(super) fn clean_linux_env(command: &mut Command) {
    let vars: std::collections::HashMap<String, String> = std::env::vars().collect();
    let env = linux_game_env(&vars, std::path::Path::new("/run/opengl-driver/lib").is_dir());
    for k in env.remove {
        command.env_remove(k);
    }
    for (k, v) in [("LD_LIBRARY_PATH", env.ld_library_path), ("LD_PRELOAD", env.ld_preload)] {
        match v {
            Some(v) => command.env(k, v),
            None => command.env_remove(k),
        };
    }
}

/// Nom du fichier fontconfig que le launcher (AppImage) pose dans son dossier de données pour masquer les polices COLRv1 : le
/// WebKitGTK embarqué plante (assertion dans le Skia de `colrv1_configure_skpaint`) à l'affichage d'un émoji couleur COLRv1
/// (ex. `Noto-COLRv1.ttf` sous Fedora), ce qui fige l'interface sur les pages de descriptions de mods.
pub const FONTCONFIG_NO_COLRV1: &str = "cubelink-no-colrv1.conf";

/// Contenu de [`FONTCONFIG_NO_COLRV1`] : la configuration du système, moins les polices COLRv1.
pub const FONTCONFIG_NO_COLRV1_XML: &str = r#"<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <selectfont><rejectfont><glob>*COLRv1*</glob></rejectfont></selectfont>
</fontconfig>
"#;

/// Pur : le launcher doit-il masquer les polices COLRv1 à son WebKit ? Seulement dans une AppImage (WebKit embarqué, celui du
/// système n'a pas le défaut) et sans `FONTCONFIG_FILE` déjà choisi par le joueur.
pub fn wants_no_colrv1_fonts(appdir: Option<&str>, fontconfig_file: Option<&str>) -> bool {
    appdir.is_some_and(|a| !a.is_empty()) && fontconfig_file.is_none_or(str::is_empty)
}

/// Environnement du jeu sous Linux : variables à retirer, nouvelles valeurs de `LD_LIBRARY_PATH` et `LD_PRELOAD`
/// (`None` : variable retirée).
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LinuxGameEnv {
    pub(super) remove: Vec<String>,
    pub(super) ld_library_path: Option<String>,
    pub(super) ld_preload: Option<String>,
}

/// Décision pure, voir [`LinuxGameEnv`]. Hors AppImage (`APPDIR` absent), `LD_LIBRARY_PATH` et `LD_PRELOAD` sont gardés tels quels.
#[cfg(any(target_os = "linux", test))]
pub(super) fn linux_game_env(vars: &std::collections::HashMap<String, String>, nixos_gl: bool) -> LinuxGameEnv {
    let mut remove: Vec<String> = vars
        .keys()
        .filter(|k| {
            ["GDK_", "GTK_", "WEBKIT_", "APPDIR", "APPIMAGE", "ARGV0", "OWD", "GIO_", "GSETTINGS_SCHEMA_DIR"]
                .iter()
                .any(|p| k.starts_with(p))
        })
        .cloned()
        .collect();
    // Le réglage de police du launcher ne concerne pas le jeu (il perdrait ses émojis) ; celui du joueur est gardé.
    if vars.get("FONTCONFIG_FILE").is_some_and(|f| f.ends_with(FONTCONFIG_NO_COLRV1)) {
        remove.push("FONTCONFIG_FILE".to_string());
    }
    remove.sort();
    let appdir = vars.get("APPDIR").map(|a| a.trim_end_matches('/')).filter(|a| !a.is_empty());
    // Une entrée vient de l'AppImage si elle est sous `$APPDIR` (le dossier lui-même ou un sous-chemin, pas un voisin au préfixe commun).
    let outside_appdir =
        |p: &str| appdir.is_none_or(|a| !(p == a || p.strip_prefix(a).is_some_and(|r| r.starts_with('/'))));
    let mut parts: Vec<&str> = vars
        .get("LD_LIBRARY_PATH")
        .map(|v| v.split(':').filter(|p| !p.is_empty() && outside_appdir(p)).collect())
        .unwrap_or_default();
    if nixos_gl && !parts.contains(&"/run/opengl-driver/lib") {
        parts.push("/run/opengl-driver/lib");
    }
    // `LD_PRELOAD` : liste séparée par des espaces ou des deux-points (ld.so accepte les deux).
    let preload: Vec<&str> = vars
        .get("LD_PRELOAD")
        .map(|v| v.split([' ', ':']).filter(|p| !p.is_empty() && outside_appdir(p)).collect())
        .unwrap_or_default();
    LinuxGameEnv {
        remove,
        ld_library_path: (!parts.is_empty()).then(|| parts.join(":")),
        ld_preload: (!preload.is_empty()).then(|| preload.join(" ")),
    }
}

/// Variables qui forcent le jeu en X11/XWayland (Minecraft 1.21 : LWJGL 3.4 / SDL3 crée sinon une fenêtre Wayland native,
/// que la Scène ne peut pas adopter). `WAYLAND_DISPLAY` reçoit une valeur sans socket : SDL et GLFW renoncent à Wayland.
#[cfg(any(target_os = "linux", test))]
pub(super) fn x11_forced_env() -> [(&'static str, &'static str); 3] {
    [("SDL_VIDEO_DRIVER", "x11"), ("WAYLAND_DISPLAY", "cubelink-no-wayland"), ("XDG_SESSION_TYPE", "x11")]
}
