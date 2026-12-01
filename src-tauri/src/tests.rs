use super::*;

fn hooks(test_mode: bool) -> test_hooks::Hooks {
    test_hooks::Hooks { test_mode, ..Default::default() }
}

#[test]
fn arguments_webview_de_l_environnement_ajoutes_a_ceux_de_la_fenetre() {
    let w = Some("--disable-features=msWebOOUI".to_string());
    assert_eq!(
        merge_browser_args(w.clone(), Some("--remote-debugging-port=9222 --remote-allow-origins=*")).as_deref(),
        Some("--disable-features=msWebOOUI --remote-debugging-port=9222 --remote-allow-origins=*")
    );
    assert_eq!(merge_browser_args(w.clone(), None), w);
    assert_eq!(merge_browser_args(w.clone(), Some("  ")), w);
    assert_eq!(merge_browser_args(None, Some("--x")).as_deref(), Some("--x"));
    assert_eq!(merge_browser_args(None, None), None);
}

#[test]
fn portmap_actif_sauf_en_mode_test() {
    // Production : le port est toujours ouvert sur la box (plus de relais pour servir de secours).
    assert!(iroh_options(&hooks(false)).portmap);
    // Mode test : rien n'est ouvert sur la box de la machine de test.
    assert!(!iroh_options(&hooks(true)).portmap);
}

#[test]
fn delai_d_inactivite_configurable_en_test() {
    let mut h = hooks(true);
    h.transfer_idle_secs = Some(4);
    let o = iroh_options(&h);
    assert_eq!(o.inactivity, std::time::Duration::from_secs(4));
    assert!(o.stall_retry <= std::time::Duration::from_secs(2));
    assert_eq!(iroh_options(&hooks(true)).inactivity, iroh_backend::DEFAULT_INACTIVITY);
}

#[test]
fn launcher_x11_seulement_si_la_scene_peut_servir() {
    assert!(linux_launcher_x11(true, false, true, || true));
    // « Jeu integre » coupe : Wayland natif garde.
    assert!(!linux_launcher_x11(true, false, true, || false));
    // Sans DISPLAY, coupe-circuit ou mode test : rien n'est force, et le reglage n'est meme pas lu.
    for (display, no_stage, allowed) in [(false, false, true), (true, true, true), (true, false, false)] {
        assert!(!linux_launcher_x11(display, no_stage, allowed, || panic!("reglage lu pour rien")));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn identifiant_conforme_a_tauri_conf() {
    let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    assert_eq!(conf["identifier"], IDENTIFIER);
}
