//! Comptes hors ligne, changement de compte, persistance et migration.

use super::*;

#[test]
fn offline_accepte_sans_drapeau_et_emet() {
    let dir = tempfile::tempdir().unwrap();
    let (st, ev) = test_state(dir.path());
    let p = st.auth_offline_login("Notch").unwrap();
    assert!(matches!(p, Profile::Offline { ref name, .. } if name == "Notch"));
    assert_eq!(st.auth_status(), Some(p.clone()));
    assert_eq!(names(&ev), ["auth://accounts", "auth://state"]);
    assert_eq!(ev.lock().unwrap()[1].1, serde_json::to_value(Some(&p)).unwrap());
    st.auth_logout().unwrap();
    assert!(st.auth_status().is_none());
    assert!(st.auth_accounts().accounts.is_empty());
}

#[test]
fn pseudo_invalide_refuse_sans_effet() {
    let dir = tempfile::tempdir().unwrap();
    let (st, ev) = test_state(dir.path());
    for n in ["x", "", "pseudo trop long !!", "é_é_é", "a-b-c"] {
        assert!(st.auth_offline_login(n).is_err(), "{n}");
    }
    assert!(st.auth_accounts().accounts.is_empty());
    assert!(ev.lock().unwrap().is_empty());
    assert!(!st.paths.accounts_file.exists());
}

#[test]
fn meme_pseudo_meme_compte() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    st.auth_offline_login("Notch").unwrap();
    st.auth_offline_login("Alex").unwrap();
    st.auth_offline_login("Notch").unwrap();
    let s = st.auth_accounts();
    assert_eq!(s.accounts.len(), 2);
    assert_eq!(s.active.as_deref(), Some(core_lib::auth::offline::offline_uuid("Notch").as_str()));
}

#[test]
fn deux_en_ligne_un_hors_ligne_switch_remove_et_persistance() {
    let dir = tempfile::tempdir().unwrap();
    let (st, ev) = test_state(dir.path());
    let far = now_secs() + 100_000;
    seed(&st, online("Alice", "u-a", "rt-a", far), true);
    seed(&st, online("Bob", "u-b", "rt-b", far), true);
    let off = st.auth_offline_login("Crack").unwrap();
    let s = st.auth_accounts();
    assert_eq!(s.accounts.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Alice", "Bob", "Crack"]);
    assert_eq!(s.accounts[2].kind, AccountKind::Offline);
    assert_eq!(s.active.as_deref(), Some(profile_uuid(&off)));
    assert_eq!(st.auth_status(), Some(off));

    // switch vers un compte en ligne : profil, mémoire (lu par l'onglet amis) et événements
    ev.lock().unwrap().clear();
    let p = st.auth_switch("u-a").unwrap();
    assert_eq!(p, Profile::Online { name: "Alice".into(), uuid: "u-a".into() });
    assert_eq!(st.profile_name().as_deref(), Some("Alice"));
    assert_eq!(names(&ev), ["auth://accounts", "auth://state"]);
    // même compte : seule la liste est republiée
    ev.lock().unwrap().clear();
    st.auth_switch("u-a").unwrap();
    assert_eq!(names(&ev), ["auth://accounts"]);
    assert!(st.auth_switch("inconnu").unwrap_err().contains("introuvable"));

    // « redémarrage » : nouvel état sur le même dossier
    drop(st);
    let (st, ev) = test_state(dir.path());
    assert_eq!(st.auth_accounts().accounts.len(), 3);
    assert_eq!(st.auth_accounts().active.as_deref(), Some("u-a"));
    assert_eq!(st.auth_status(), Some(Profile::Online { name: "Alice".into(), uuid: "u-a".into() }));

    // retrait d'un compte non actif : l'actif ne change pas, un seul événement
    st.auth_remove("u-b").unwrap();
    assert_eq!(st.auth_accounts().active.as_deref(), Some("u-a"));
    assert_eq!(names(&ev), ["auth://accounts"]);
    st.auth_remove("u-b").unwrap();
    assert_eq!(names(&ev).len(), 1, "retrait d'un compte absent : sans effet");

    // retrait de l'actif : bascule sur le premier restant (Crack), puis plus rien
    ev.lock().unwrap().clear();
    st.auth_remove("u-a").unwrap();
    let s = st.auth_accounts();
    assert_eq!(s.accounts.len(), 1);
    assert_eq!(s.active.as_deref(), Some(s.accounts[0].id.as_str()));
    assert_eq!(st.auth_status().map(|p| profile_name(&p).to_string()), Some("Crack".into()));
    assert_eq!(names(&ev), ["auth://accounts", "auth://state"]);
    st.auth_logout().unwrap();
    assert_eq!(st.auth_accounts(), AccountsState::default());
    assert!(st.auth_status().is_none());
    let last = ev.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, ("auth://state".to_string(), serde_json::Value::Null));
}

#[test]
fn migration_de_tokens_bin() {
    let dir = tempfile::tempdir().unwrap();
    let (st, ev) = test_state(dir.path());
    let far = now_secs() + 100_000;
    let old = online("Steve", UUID, "rt-old", far);
    st.token_store().save(&old).unwrap();
    assert!(st.paths.tokens_file.exists() && !st.paths.accounts_file.exists());

    let s = st.auth_accounts();
    assert_eq!(s.active.as_deref(), Some(UUID));
    assert_eq!(s.accounts.len(), 1);
    assert_eq!(s.accounts[0].kind, AccountKind::Online);
    assert!(st.paths.accounts_file.exists());
    assert!(!st.paths.tokens_file.exists(), "ancien fichier supprimé après écriture réussie");
    assert_eq!(entry_of(&st, UUID).to_stored(), Some(old.clone()));
    assert_eq!(st.auth_status(), Some(old.profile.clone()));
    assert!(ev.lock().unwrap().is_empty(), "lecture seule : aucun événement");
    // idempotent
    assert_eq!(st.auth_accounts(), s);
}

#[test]
fn migration_tokens_illisible_laisse_le_fichier() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    std::fs::write(&st.paths.tokens_file, b"corrompu").unwrap();
    assert!(st.auth_accounts().accounts.is_empty());
    assert!(st.paths.tokens_file.exists());
    assert!(!st.paths.accounts_file.exists());
}
