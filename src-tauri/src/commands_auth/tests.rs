mod accounts;
mod launch_token;
mod login;
mod refresh;

use super::clients::{mc_token_usable, MIN_LAUNCH_TOKEN_SECS, MIN_USABLE_TOKEN_SECS, REFRESH_MARGIN_SECS};
use super::*;
use crate::state::now_secs;
use crate::state::test_support::{test_state, Events};
use core_lib::auth::accounts::{profile_name, profile_uuid, AccountEntry, AccountKind};
use core_lib::auth::device::{DeviceCode, DeviceCodeClient};
use core_lib::auth::minecraft::MinecraftClient;
use core_lib::auth::tokens::StoredTokens;
use core_lib::auth::xbox::XboxClient;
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
