//! Jeton Minecraft au lancement du jeu.

use super::*;

// --- Marge du jeton Minecraft au lancement (#73) ---

/// Jeton Minecraft à `mc_in` secondes, jeton Microsoft frais (~1 h comme en réel).
fn mc_in(mc_in: i64) -> StoredTokens {
    let now = now_secs();
    StoredTokens { ms_expires_at: now + 3600, minecraft_expires_at: now + mc_in, ..online("Steve", UUID, "old-rt", 0) }
}

#[test]
fn marge_du_jeton_minecraft() {
    let now = 1_000_000;
    assert!(mc_token_usable(now + 4 * 3600 + 1, now, MIN_LAUNCH_TOKEN_SECS));
    assert!(!mc_token_usable(now + 4 * 3600, now, MIN_LAUNCH_TOKEN_SECS));
    assert!(!mc_token_usable(now + 3600, now, MIN_LAUNCH_TOKEN_SECS));
    assert!(!mc_token_usable(now + 30, now, MIN_LAUNCH_TOKEN_SECS));
    assert!(mc_token_usable(now + 31, now, MIN_USABLE_TOKEN_SECS));
    assert!(!mc_token_usable(now + 30, now, MIN_USABLE_TOKEN_SECS));
    assert!(!mc_token_usable(now - 1, now, MIN_USABLE_TOKEN_SECS));
    assert!(!mc_token_usable(i64::MAX, i64::MAX, 60), "pas de dépassement");
}

#[tokio::test]
async fn lancement_renouvelle_un_jeton_qui_expire_dans_une_heure() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    seed(&st, mc_in(3600), true);
    let s = MockServer::start().await;
    mount(&s, "POST", "/token", 200, json!({"access_token":"ms-at","refresh_token":"new-rt","expires_in":3600})).await;
    mount_chain(&s).await;
    let (a, b, c) = clients(&s);
    assert_eq!(st.online_token_with(&a, &b, &c).await.unwrap(), "new-mc");
    let saved = entry_of(&st, UUID).to_stored().unwrap();
    assert_eq!(
        (saved.minecraft_token.as_str(), saved.ms_refresh_token.as_str()),
        ("new-mc", "new-rt"),
        "jeton neuf réenregistré"
    );
    assert!(saved.minecraft_expires_at > now_secs() + MIN_LAUNCH_TOKEN_SECS, "pas de boucle de renouvellement");
    // lancement suivant : jeton à 24 h, aucun appel réseau de plus
    let calls = s.received_requests().await.unwrap().len();
    assert_eq!(st.online_token_with(&a, &b, &c).await.unwrap(), "new-mc");
    assert_eq!(s.received_requests().await.unwrap().len(), calls);
}

#[tokio::test]
async fn lancement_garde_un_jeton_frais_sans_reseau() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    seed(&st, mc_in(24 * 3600), true);
    let s = MockServer::start().await;
    let (a, b, c) = clients(&s);
    assert_eq!(st.online_token_with(&a, &b, &c).await.unwrap(), "mc-old-rt");
    assert!(s.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn lancement_hors_ligne_reutilise_un_jeton_encore_valide() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    seed(&st, mc_in(3600), true);
    let s = MockServer::start().await;
    mount(&s, "POST", "/token", 503, json!({"error":"temporarily_unavailable"})).await;
    let (a, b, c) = clients(&s);
    assert_eq!(st.online_token_with(&a, &b, &c).await.unwrap(), "mc-old-rt");
    // serveur injoignable (échec réseau, port fermé) : même repli
    let down = DeviceCodeClient::with_base_url("cid", "http://127.0.0.1:1");
    assert_eq!(st.online_token_with(&down, &b, &c).await.unwrap(), "mc-old-rt");
}

#[tokio::test]
async fn lancement_hors_ligne_refuse_un_jeton_expire_ou_presque() {
    for left in [-10, 10] {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        seed(&st, mc_in(left), true);
        let s = MockServer::start().await;
        mount(&s, "POST", "/token", 503, json!({"error":"temporarily_unavailable"})).await;
        let (a, b, c) = clients(&s);
        let e = st.online_token_with(&a, &b, &c).await.unwrap_err();
        assert!(e.contains("impossible de renouveler"), "{e}");
    }
}

#[tokio::test]
async fn lancement_session_revoquee_ne_reutilise_pas_le_jeton() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    seed(&st, mc_in(3600), true);
    let s = MockServer::start().await;
    mount(&s, "POST", "/token", 400, json!({"error":"invalid_grant","error_description":"expired"})).await;
    let (a, b, c) = clients(&s);
    assert_eq!(st.online_token_with(&a, &b, &c).await.unwrap_err(), "session expirée : reconnectez-vous");
}
