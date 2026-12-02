//! Connexion par code d'appareil et jeton du compte actif.

use super::*;

#[test]
fn annuler_la_connexion_invalide_le_code_attendu() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let code = |d: &str| DeviceCode {
        user_code: "AB".into(),
        verification_uri: "u".into(),
        device_code: d.into(),
        expires_in: 900,
        interval: 5,
    };
    *lock(&st.pending_login) = Some(code("a"));
    assert!(st.ensure_login_pending(&code("a")).is_ok());
    // Un nouveau code remplace l'ancien : l'ancienne interrogation n'a plus le droit d'enregistrer.
    *lock(&st.pending_login) = Some(code("b"));
    assert!(st.ensure_login_pending(&code("a")).unwrap_err().contains("annulée"));
    assert!(st.ensure_login_pending(&code("b")).is_ok());
    st.auth_cancel_login();
    assert!(st.ensure_login_pending(&code("b")).unwrap_err().contains("annulée"));
}

#[tokio::test]
async fn poll_sans_begin() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert!(st.auth_poll_login().await.unwrap_err().contains("aucune connexion"));
}

#[tokio::test]
async fn compte_hors_ligne_sans_jeton_en_ligne_mais_lancement_possible() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let p = st.auth_offline_login("Notch").unwrap();
    assert!(st.online_token().await.unwrap_err().contains("hors ligne"));
    assert_eq!(st.auth_status_refresh().await, Some(p), "profil hors ligne utilisable sans réseau");
    st.auth_logout().unwrap();
    assert!(st.online_token().await.unwrap_err().contains("connectez-vous"));
}

#[tokio::test]
async fn online_token_du_compte_actif_seulement() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let far = now_secs() + 100_000;
    seed(&st, online("Alice", "u-a", "rt-a", far), true);
    seed(&st, online("Bob", "u-b", "rt-b", far), false);
    assert_eq!(st.online_token().await.unwrap(), "mc-rt-a");
    st.auth_switch("u-b").unwrap();
    assert_eq!(st.online_token().await.unwrap(), "mc-rt-b");
}
