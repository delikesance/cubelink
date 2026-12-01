//! Tests de l'environnement Linux du jeu.

use super::env::{linux_game_env, wants_no_colrv1_fonts, x11_forced_env, FONTCONFIG_NO_COLRV1_XML};
use super::plan::{is_env_assignment, wrap};
use super::*;

#[test]
fn x11_force_env_invalidates_wayland() {
    let e: std::collections::HashMap<_, _> = x11_forced_env().into_iter().collect();
    assert_eq!(e["SDL_VIDEO_DRIVER"], "x11");
    assert_eq!(e["XDG_SESSION_TYPE"], "x11");
    assert!(!std::path::Path::new("/run/user/0").join(e["WAYLAND_DISPLAY"]).exists());
}

#[test]
fn game_env_drops_launcher_vars_and_appdir_libs() {
    let vars: std::collections::HashMap<String, String> = [
        ("GDK_BACKEND", "x11"),
        ("WEBKIT_DISABLE_DMABUF_RENDERER", "1"),
        ("APPDIR", "/tmp/.mount_x"),
        ("LD_LIBRARY_PATH", "/tmp/.mount_x/usr/lib:/opt/gl"),
        ("HOME", "/h"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let env = linux_game_env(&vars, true);
    assert_eq!(env.remove, ["APPDIR", "GDK_BACKEND", "WEBKIT_DISABLE_DMABUF_RENDERER"]);
    assert_eq!(env.ld_library_path.as_deref(), Some("/opt/gl:/run/opengl-driver/lib"));
    assert_eq!(env.ld_preload, None);
}

#[test]
fn polices_colrv1_masquees_seulement_en_appimage_sans_choix_du_joueur() {
    assert!(wants_no_colrv1_fonts(Some("/tmp/.mount_x"), None));
    assert!(wants_no_colrv1_fonts(Some("/tmp/.mount_x"), Some("")));
    assert!(!wants_no_colrv1_fonts(None, None), "hors AppImage : WebKit du systeme");
    assert!(!wants_no_colrv1_fonts(Some(""), None));
    assert!(!wants_no_colrv1_fonts(Some("/tmp/.mount_x"), Some("/home/j/fonts.conf")), "choix du joueur respecte");
    assert!(FONTCONFIG_NO_COLRV1_XML.contains("*COLRv1*"));
}

#[test]
fn jeu_ne_recoit_pas_le_reglage_de_police_du_launcher_mais_garde_celui_du_joueur() {
    let mk = |f: &str| -> std::collections::HashMap<String, String> {
        [("FONTCONFIG_FILE".to_string(), f.to_string())].into_iter().collect()
    };
    assert_eq!(linux_game_env(&mk("/d/cubelink-no-colrv1.conf"), false).remove, ["FONTCONFIG_FILE"]);
    assert!(linux_game_env(&mk("/home/j/fonts.conf"), false).remove.is_empty());
}

fn vars(list: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn ld_preload_keeps_player_tools_and_drops_appimage_entries() {
    let env = linux_game_env(
        &vars(&[
            ("APPDIR", "/tmp/.mount_x/"),
            ("LD_PRELOAD", "/tmp/.mount_x/usr/lib/libhook.so:/usr/lib/libMangoHud.so /tmp/.mount_xy/libgamemode.so"),
        ]),
        false,
    );
    assert_eq!(env.ld_preload.as_deref(), Some("/usr/lib/libMangoHud.so /tmp/.mount_xy/libgamemode.so"));
    assert!(!env.remove.contains(&"LD_PRELOAD".to_string()));
}

#[test]
fn ld_preload_only_appimage_entries_is_removed() {
    let env = linux_game_env(&vars(&[("APPDIR", "/a"), ("LD_PRELOAD", "/a/lib/x.so")]), false);
    assert_eq!(env.ld_preload, None);
}

#[test]
fn outside_appimage_ld_vars_are_kept() {
    let env = linux_game_env(&vars(&[("LD_PRELOAD", "libfoo.so"), ("LD_LIBRARY_PATH", "/opt/a:/opt/b")]), false);
    assert_eq!(env.ld_preload.as_deref(), Some("libfoo.so"));
    assert_eq!(env.ld_library_path.as_deref(), Some("/opt/a:/opt/b"));
    assert!(env.remove.is_empty());
}

#[test]
fn wrapper_goes_in_front_of_java() {
    let shown = vec!["-Xmx2G".to_string(), "***".to_string()];
    let w = vec!["gamemoderun".to_string(), "mangohud".to_string()];
    let (prog, args, shown, wrapped) =
        wrap(&w, Path::new("/jdk/bin/java"), &["-Xmx2G".into(), "tok".into()], shown.clone());
    if cfg!(windows) {
        assert!(!wrapped);
        return;
    }
    assert!(wrapped);
    assert_eq!(prog, PathBuf::from("gamemoderun"));
    assert_eq!(args, ["mangohud", "/jdk/bin/java", "-Xmx2G", "tok"]);
    assert_eq!(shown, ["mangohud", "/jdk/bin/java", "-Xmx2G", "***"]);
    let env = vec!["__NV_PRIME_RENDER_OFFLOAD=1".to_string(), "mangohud".to_string()];
    let (prog, args, _, _) = wrap(&env, Path::new("java"), &[], vec![]);
    assert_eq!(
        (prog, args),
        (PathBuf::from("env"), vec!["__NV_PRIME_RENDER_OFFLOAD=1".to_string(), "mangohud".into(), "java".into()])
    );
    assert!(!is_env_assignment("/opt/a=b/run") && !is_env_assignment("=x") && !is_env_assignment("1A=b"));
    let (prog, args, _, wrapped) = wrap(&[], Path::new("java"), &["a".into()], vec!["a".into()]);
    assert_eq!((prog, args, wrapped), (PathBuf::from("java"), vec!["a".to_string()], false));
}
