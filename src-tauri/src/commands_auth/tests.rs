use super::*;
use crate::state::test_support::{test_state, Events};
use core_lib::auth::accounts::{profile_name, profile_uuid, AccountKind};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ID: &str = "069a79f444e94726a5befca90e38aaf5";
const UUID: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5";

fn online(name: &str, uuid: &str, rt: &str, expires: i64) -> StoredTokens {
    StoredTokens {
        ms_refresh_token: rt.into(),
        ms_expires_at: expires,
        minecraft_token: format!("mc-{rt}"),
        minecraft_expires_at: expires,
        profile: Profile::Online { name: name.into(), uuid: uuid.into() },
    }
}

fn expired(now: i64) -> StoredTokens {
    online("Steve", UUID, "old-rt", now - 10)
}

/// Ajoute un compte en ligne comme le fait `auth_poll_login` (sans réseau, sans toucher la mémoire ni les événements).
fn seed(st: &AppState, t: StoredTokens, make_active: bool) {
    let e = AccountEntry::from_stored(t);
    st.update_accounts(|f| {
        if make_active || f.active.is_none() {
            f.active = Some(e.id.clone());
        }
        f.upsert(e);
        Ok(())
    })
    .unwrap();
}

fn entry_of(st: &AppState, id: &str) -> AccountEntry {
    st.account_store().load().unwrap().unwrap().get(id).cloned().unwrap()
}

fn names(ev: &Events) -> Vec<String> {
    ev.lock().unwrap().iter().map(|(n, _)| n.clone()).collect()
}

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

// --- Renouvellement de session (serveurs HTTP simulés, aucun vrai jeton) ---

async fn mount(s: &MockServer, m: &str, p: &str, status: u16, body: serde_json::Value) {
    Mock::given(method(m)).and(path(p)).respond_with(ResponseTemplate::new(status).set_body_json(body)).mount(s).await;
}

async fn mount_chain(s: &MockServer) {
    mount(s, "POST", "/user/authenticate", 200, json!({"Token":"xbl","DisplayClaims":{"xui":[{"uhs":"h1"}]}})).await;
    mount(s, "POST", "/xsts/authorize", 200, json!({"Token":"xsts","DisplayClaims":{"xui":[{"uhs":"h2"}]}})).await;
    mount(s, "POST", "/authentication/login_with_xbox", 200, json!({"access_token":"new-mc","expires_in":86400})).await;
    mount(s, "GET", "/entitlements/mcstore", 200, json!({"items":[{"name":"game_minecraft"}]})).await;
    mount(s, "GET", "/minecraft/profile", 200, json!({"id":ID,"name":"Steve"})).await;
}

fn clients(s: &MockServer) -> (DeviceCodeClient, XboxClient, MinecraftClient) {
    (
        DeviceCodeClient::with_base_url("cid", s.uri()),
        XboxClient::with_base_urls(s.uri(), s.uri()),
        MinecraftClient::with_base_url(s.uri()),
    )
}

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
