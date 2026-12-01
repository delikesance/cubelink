use super::*;
use crate::state::test_support::test_state;

#[test]
fn aller_retour_et_defauts() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(st.settings_get(), default_settings());
    let mut s = default_settings();
    s.default_ram_mb = 6144;
    s.close_on_launch = true;
    s.trust_default = TrustLevel::Always;
    assert_eq!(st.settings_set(s.clone()).unwrap(), s);
    // Redémarrage : relecture depuis le fichier.
    let (st2, _) = test_state(dir.path());
    assert_eq!(st2.settings_get(), s);
}

#[test]
fn refuse_valeurs_invalides() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let mut s = default_settings();
    s.default_ram_mb = 10;
    assert!(st.settings_set(s).is_err());
    let mut s = default_settings();
    s.default_ram_mb = 511;
    assert!(st.settings_set(s).is_err());
    let mut s = default_settings();
    s.default_ram_mb = MAX_RAM_MB + 1;
    assert!(st.settings_set(s).is_err());
    let mut s = default_settings();
    s.java_path = Some("C:\\Windows\\notepad.exe".into());
    assert!(st.settings_set(s).is_err());
    assert_eq!(st.settings_get(), default_settings());
}

#[test]
fn memoire_automatique_par_defaut_et_acceptee() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(default_settings().default_ram_mb, RAM_AUTO);
    assert!(default_settings().ram_auto_migrated);
    assert_eq!(st.settings_get().default_ram_mb, 0);
    let mut s = default_settings();
    s.default_ram_mb = 512;
    assert!(st.settings_set(s).is_ok());
    let mut s = default_settings();
    s.default_ram_mb = RAM_AUTO;
    assert_eq!(st.settings_set(s).unwrap().default_ram_mb, 0);
}

fn old_json(ram: u32, migrated: Option<bool>) -> String {
    let flag = migrated.map(|m| format!(r#","ram_auto_migrated":{m}"#)).unwrap_or_default();
    format!(
        r#"{{"language":"fr","default_ram_mb":{ram},"java_path":null,"trust_default":"ask","allow_relay":true,"close_on_launch":true,"relay_only":false,"share_mods":true{flag}}}"#
    )
}

#[test]
fn migration_de_l_ancienne_valeur_d_usine_vers_automatique() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("settings.json");
    // 4096 jamais migré : devient Automatique.
    std::fs::write(&f, old_json(4096, None)).unwrap();
    let s = load_settings(&f);
    assert_eq!((s.default_ram_mb, s.ram_auto_migrated), (RAM_AUTO, true));
    // Une valeur choisie à la main reste manuelle.
    std::fs::write(&f, old_json(6144, None)).unwrap();
    let s = load_settings(&f);
    assert_eq!((s.default_ram_mb, s.ram_auto_migrated), (6144, true));
    // Déjà migré : un 4096 choisi ensuite à la main est gardé.
    std::fs::write(&f, old_json(4096, Some(true))).unwrap();
    assert_eq!(load_settings(&f).default_ram_mb, 4096);
    // Automatique enregistré : rien ne bouge.
    std::fs::write(&f, old_json(0, Some(true))).unwrap();
    assert_eq!(load_settings(&f).default_ram_mb, RAM_AUTO);
}

#[test]
fn migration_enregistree_au_premier_settings_set() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), old_json(4096, None)).unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(st.settings_get().default_ram_mb, RAM_AUTO);
    // L'utilisateur passe en manuel à 4096 : après redémarrage, c'est toujours 4096.
    let mut s = st.settings_get();
    s.default_ram_mb = 4096;
    st.settings_set(s).unwrap();
    let (st2, _) = test_state(dir.path());
    assert_eq!(st2.settings_get().default_ram_mb, 4096);
}

#[test]
fn system_ram_mb_lit_la_vraie_memoire() {
    #[cfg(target_os = "linux")]
    {
        let kib: u64 = std::fs::read_to_string("/proc/meminfo")
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("MemTotal:"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(u64::from(system_ram_mb().unwrap()), kib / 1024);
    }
    assert!(system_ram_mb().is_some_and(|m| m >= 256));
}

/// #55 : plus aucun relais n0 ; `allow_relay` et `relay_only` n'existent plus. Un ancien fichier qui les contient
/// (même contradictoires) se charge sans erreur, ses autres champs sont gardés, et ils disparaissent à la
/// réécriture.
#[test]
fn anciens_reglages_relais_ignores_puis_supprimes() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let f = &st.paths.settings_file;
    std::fs::write(f, br#"{"language":"fr","default_ram_mb":6144,"java_path":null,"trust_default":"ask","allow_relay":false,"close_on_launch":true,"relay_only":true,"share_mods":true,"discovery":true}"#).unwrap();
    let s = load_settings(f);
    assert_eq!(s.default_ram_mb, 6144, "l'ancien fichier est bien lu, pas remplacé par les défauts");
    assert!(s.close_on_launch);
    st.settings_set(s).unwrap();
    let rewritten = std::fs::read_to_string(f).unwrap();
    for k in ["allow_relay", "relay_only", "discovery"] {
        assert!(!rewritten.contains(k), "{k} doit disparaître à la réécriture : {rewritten}");
    }
}

#[test]
fn faux_java_seulement_en_mode_test() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake-java.cmd");
    std::fs::write(&fake, b"@echo off").unwrap();
    let mut s = default_settings();
    s.java_path = Some(fake.to_str().unwrap().into());
    assert!(validate_with(&s, true).is_ok());
    assert!(validate_with(&s, false).is_err());
}

#[test]
fn refuse_raccourci_invalide() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let mut s = default_settings();
    s.overlay_hotkey = "Ctrl+Shift+".into();
    let e = st.settings_set(s.clone()).unwrap_err();
    assert!(e.contains("raccourci"), "{e}");
    s.overlay_hotkey = "Alt+F9".into();
    assert!(st.settings_set(s).is_ok());
}

#[test]
fn ancien_settings_json_se_charge_avec_les_defauts_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("settings.json");
    std::fs::write(&f, br#"{"language":"fr","default_ram_mb":6144,"java_path":null,"trust_default":"ask","allow_relay":true,"close_on_launch":true,"relay_only":false,"share_mods":true}"#).unwrap();
    let s = load_settings(&f);
    assert_eq!(s.default_ram_mb, 6144, "l'ancien fichier est bien lu, pas remplacé par les défauts");
    assert!(s.overlay_enabled);
    assert_eq!(s.overlay_hotkey, "Ctrl+Shift+C");
    assert!(s.embedded_game, "jeu integre : active par defaut pour un ancien fichier");
}

#[test]
fn jeu_integre_enregistre_et_transmis_a_la_scene() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert!(st.stage.wanted(), "active par defaut");
    let mut s = default_settings();
    s.embedded_game = false;
    assert!(!st.settings_set(s).unwrap().embedded_game);
    assert!(!st.stage.wanted());
    assert!(!st.stage.available(), "reglage coupe : le prochain lancement est hors de la fenetre du launcher");
    // Redemarrage : le reglage enregistre est relu et transmis.
    let (st2, _) = test_state(dir.path());
    assert!(!st2.settings_get().embedded_game);
    assert!(!st2.stage.wanted());
}

#[test]
fn fichier_corrompu_donne_les_defauts() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), b"{pas du json").unwrap();
    assert_eq!(load_settings(&dir.path().join("settings.json")), default_settings());
}

/// Cache réel sur disque : taille, vidage, instance et monde intacts, refus pendant une partie.
#[test]
fn cache_taille_puis_vidage_sans_toucher_instances_ni_mondes() {
    use core_lib::store::index::object_rel_path;
    use core_lib::store::link::link_into;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let put = |n: u8, size: usize| {
        let sha = format!("{:064x}", n);
        let rel = object_rel_path(&sha).unwrap();
        let p = st.paths.store.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![n; size]).unwrap();
        st.store.insert(&sha, &rel, size as u64).unwrap();
        p
    };
    let (used, free1, free2) = (put(1, 100), put(2, 1000), put(3, 50));
    let game = st.paths.instances.join("inst").join("minecraft");
    std::fs::create_dir_all(game.join("saves/monde")).unwrap();
    std::fs::write(game.join("saves/monde/level.dat"), b"monde").unwrap();
    link_into(&game, "mods/utilise.jar", &used).unwrap();

    // Les objets tout juste téléchargés sont protégés : rien à libérer pour le vrai délai.
    assert_eq!(st.cache_size().unwrap(), 0);
    assert_eq!(st.cache_clear().unwrap(), 0);
    assert!(free1.exists());

    // Avec des objets « anciens » : la taille annoncée est exactement ce qui est libéré.
    let rep = st.cache_run(true, Duration::ZERO).unwrap();
    assert_eq!(rep.bytes_freed, 1050);
    assert!(free1.exists() && free2.exists(), "le calcul ne supprime rien");
    assert_eq!(st.cache_clear_aged(Duration::ZERO).unwrap(), 1050);
    assert!(!free1.exists() && !free2.exists());
    assert!(used.exists(), "l'objet lié à une instance reste");
    assert_eq!(std::fs::read(game.join("mods/utilise.jar")).unwrap(), vec![1u8; 100]);
    assert_eq!(std::fs::read(game.join("saves/monde/level.dat")).unwrap(), b"monde");
    assert_eq!(st.cache_run(true, Duration::ZERO).unwrap().bytes_freed, 0);

    // Partie ou transfert en cours : refus lisible, rien n'est supprimé.
    *lock(&st.game) = Some("inst".into());
    let err = st.cache_clear_aged(Duration::ZERO).unwrap_err();
    assert!(err.contains("en cours"), "{err}");
    *lock(&st.game) = None;
    assert!(!st.cache_busy.load(std::sync::atomic::Ordering::SeqCst), "le drapeau est relâché");
}

fn ecrire(dir: &Path, json: &str) -> std::path::PathBuf {
    let f = dir.join("settings.json");
    std::fs::write(&f, json).unwrap();
    f
}

const PRIVES: &str = r#""trust_default":"always","allow_relay":false,"close_on_launch":true,"relay_only":false,"share_mods":false,"discovery":false,"lan_auto":false,"overlay_enabled":false,"embedded_game":false,"open_to_all_friends":false,"start_with_os":false"#;

fn verifie_prives(s: &Settings) {
    assert_eq!(s.trust_default, TrustLevel::Always);
    assert!(!s.share_mods && !s.lan_auto);
    assert!(!s.overlay_enabled && !s.embedded_game && !s.start_with_os && s.close_on_launch);
}

#[test]
fn java_path_disparu_conserve_les_autres_reglages() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake-java.sh");
    let json = format!(
        r#"{{"language":"en","default_ram_mb":6144,"java_path":{:?},"overlay_hotkey":"Alt+F9",{PRIVES}}}"#,
        fake.to_str().unwrap()
    );
    let f = ecrire(dir.path(), &json);
    let (s, w) = sanitize(
        overlay_on_defaults(serde_json::from_str::<serde_json::Value>(&json).unwrap().as_object().unwrap()),
        true,
    );
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(s.java_path, None);
    verifie_prives(&s);
    assert_eq!((s.language.as_str(), s.default_ram_mb, s.overlay_hotkey.as_str()), ("en", 6144, "Alt+F9"));
    // Chemin réel (mode test désactivé : le nom fake-java.sh est refusé) : le reste est conservé aussi.
    let l = load_settings(&f);
    verifie_prives(&l);
    assert_eq!(l.default_ram_mb, 6144);
    assert_eq!(l.java_path, None);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), json, "le fichier n'est pas réécrit au chargement");
    // Le disque revient : le chemin est retrouvé.
    std::fs::write(&fake, b"#!/bin/sh").unwrap();
    let (s2, w2) = sanitize(
        overlay_on_defaults(serde_json::from_str::<serde_json::Value>(&json).unwrap().as_object().unwrap()),
        true,
    );
    assert!(w2.is_empty(), "{w2:?}");
    assert_eq!(s2.java_path.as_deref(), fake.to_str());
}

#[test]
fn java_path_au_nom_invalide_ignore_le_reste_garde() {
    let dir = tempfile::tempdir().unwrap();
    let json = format!(r#"{{"language":"fr","default_ram_mb":6144,"java_path":"C:\\Windows\\notepad.exe",{PRIVES}}}"#);
    let s = load_settings(&ecrire(dir.path(), &json));
    assert_eq!(s.java_path, None);
    verifie_prives(&s);
    assert_eq!(s.default_ram_mb, 6144);
}

#[test]
fn raccourci_invalide_ne_reinitialise_que_le_raccourci() {
    let dir = tempfile::tempdir().unwrap();
    let json = format!(
        r#"{{"language":"en","default_ram_mb":6144,"java_path":null,"overlay_hotkey":"Ctrl+Shift+",{PRIVES}}}"#
    );
    let s = load_settings(&ecrire(dir.path(), &json));
    assert_eq!(s.overlay_hotkey, "Ctrl+Shift+C");
    verifie_prives(&s);
    assert_eq!((s.language.as_str(), s.default_ram_mb), ("en", 6144));
}

#[test]
fn ram_hors_bornes_ne_reinitialise_que_la_ram() {
    let dir = tempfile::tempdir().unwrap();
    let json =
        format!(r#"{{"language":"en","default_ram_mb":10,"java_path":null,"overlay_hotkey":"Alt+F9",{PRIVES}}}"#);
    let s = load_settings(&ecrire(dir.path(), &json));
    assert_eq!(s.default_ram_mb, RAM_AUTO);
    verifie_prives(&s);
    assert_eq!((s.language.as_str(), s.overlay_hotkey.as_str()), ("en", "Alt+F9"));
}

#[test]
fn langue_invalide_ne_reinitialise_que_la_langue() {
    let dir = tempfile::tempdir().unwrap();
    let json = format!(r#"{{"language":"fr FR!","default_ram_mb":6144,"java_path":null,{PRIVES}}}"#);
    let s = load_settings(&ecrire(dir.path(), &json));
    assert_eq!(s.language, "fr");
    assert_eq!(s.default_ram_mb, 6144);
    verifie_prives(&s);
}

#[test]
fn champ_de_mauvais_type_ne_reinitialise_que_ce_champ() {
    let dir = tempfile::tempdir().unwrap();
    let json = r#"{"language":"fr","default_ram_mb":"abc","java_path":null,"trust_default":"inconnu","allow_relay":false,"close_on_launch":false,"relay_only":false,"share_mods":true,"discovery":false,"start_with_os":false}"#;
    let s = load_settings(&ecrire(dir.path(), json));
    assert_eq!(s.default_ram_mb, RAM_AUTO);
    assert_eq!(s.trust_default, TrustLevel::Ask);
    assert!(!s.start_with_os);
}

#[test]
fn json_qui_n_est_pas_un_objet_donne_les_defauts() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_settings(&ecrire(dir.path(), "[1,2]")), default_settings());
    assert_eq!(load_settings(&dir.path().join("absent.json")), default_settings());
}

#[test]
fn redemarrage_avec_java_disparu_garde_les_reglages_et_permet_de_sauvegarder() {
    let dir = tempfile::tempdir().unwrap();
    let json = format!(r#"{{"language":"fr","default_ram_mb":6144,"java_path":"/disque/absent/java",{PRIVES}}}"#);
    ecrire(dir.path(), &json);
    let (st, _) = test_state(dir.path());
    let s = st.settings_get();
    assert!(!s.start_with_os);
    assert_eq!(s.java_path, None);
    // Ce que renvoie le front après ouverture des Réglages s'enregistre sans erreur.
    assert_eq!(st.settings_set(s.clone()).unwrap(), s);
    // Un chemin disparu saisi à la main reste refusé à l'enregistrement.
    let mut bad = s;
    bad.java_path = Some("/disque/absent/java".into());
    assert!(st.settings_set(bad).unwrap_err().contains("introuvable"));
}
