//! Renouvellement de la session (serveurs simulés).

use super::*;

#[tokio::test]
async fn refresh_ok_persiste_le_nouveau_refresh_token() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    seed(&st, expired(now_secs()), true);
    let s = MockServer::start().await;
    mount(&s, "POST", "/token", 200, json!({"access_token":"ms-at","refresh_token":"new-rt","expires_in":3600})).await;
    mount_chain(&s).await;
    let (a, b, c) = clients(&s);
    let t = st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap();
    assert_eq!(t.minecraft_token, "new-mc");
    let saved = entry_of(&st, UUID).to_stored().unwrap();
    assert_eq!(saved.ms_refresh_token, "new-rt", "nouveau refresh_token réenregistré");
    assert_eq!(saved.minecraft_token, "new-mc");
    assert!(!saved.needs_refresh(now_secs(), 60));
    assert_eq!(st.auth_status(), Some(saved.profile), "profil en mémoire");
    // deuxième appel : jetons frais, aucun nouvel échange
    assert_eq!(st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap().minecraft_token, "new-mc");
}

#[tokio::test]
async fn refresh_ne_touche_que_le_compte_actif() {
    let dir = tempfile::tempdir().unwrap();
    let (st, ev) = test_state(dir.path());
    let other = online("Bob", "u-b", "rt-b", now_secs() - 10);
    seed(&st, other.clone(), true);
    seed(&st, expired(now_secs()), true); // actif : Steve
    let s = MockServer::start().await;
    mount(&s, "POST", "/token", 200, json!({"access_token":"ms-at","refresh_token":"new-rt","expires_in":3600})).await;
    mount_chain(&s).await;
    let (a, b, c) = clients(&s);
    st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap();
    assert_eq!(entry_of(&st, UUID).to_stored().unwrap().ms_refresh_token, "new-rt");
    assert_eq!(entry_of(&st, "u-b").to_stored(), Some(other), "l'autre compte (expiré) reste intact");
    assert_eq!(st.auth_accounts().active.as_deref(), Some(UUID));
    assert!(ev.lock().unwrap().is_empty(), "profil inchangé : aucun événement");
    // basculer sur le compte expiré, puis le renouveler : seul lui change
    st.auth_switch("u-b").unwrap();
    let before = entry_of(&st, UUID);
    st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap();
    assert_eq!(entry_of(&st, UUID), before);
    assert_eq!(entry_of(&st, "u-b").to_stored().unwrap().minecraft_token, "new-mc");
}

#[tokio::test]
async fn refresh_refuse_ne_panique_pas_et_laisse_les_jetons_et_le_hors_ligne() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let old = expired(now_secs());
    seed(&st, old.clone(), true);
    let s = MockServer::start().await;
    mount(&s, "POST", "/token", 400, json!({"error":"invalid_grant","error_description":"expired"})).await;
    let (a, b, c) = clients(&s);
    let e = st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap_err();
    assert!(
        matches!(&e, RefreshFailure::Revoked(m) if m.contains("reconnectez-vous") && !m.contains("old-rt")),
        "{e:?}"
    );
    assert_eq!(entry_of(&st, UUID).to_stored(), Some(old), "jetons inchangés");
    assert!(st.auth_status().is_none());
    // un compte hors ligne reste utilisable ; le compte expiré reste dans la liste
    let p = st.auth_offline_login("Notch").unwrap();
    assert_eq!(st.auth_status_refresh().await, Some(p));
    assert_eq!(st.auth_accounts().accounts.len(), 2);
}

#[tokio::test]
async fn refresh_transitoire_et_sans_session() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let s = MockServer::start().await;
    let (a, b, c) = clients(&s);
    assert_eq!(st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap_err(), RefreshFailure::NoSession);
    st.auth_offline_login("Notch").unwrap();
    assert_eq!(
        st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap_err(),
        RefreshFailure::NoSession,
        "compte hors ligne : pas de jeton"
    );
    seed(&st, expired(now_secs()), true);
    mount(&s, "POST", "/token", 503, json!({"error":"temporarily_unavailable"})).await;
    assert!(matches!(
        st.refresh_with(&a, &b, &c, REFRESH_MARGIN_SECS).await.unwrap_err(),
        RefreshFailure::Transient(_)
    ));
    assert_eq!(entry_of(&st, UUID).to_stored().unwrap().ms_refresh_token, "old-rt");
}
