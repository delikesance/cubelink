//! Recontacter un ami à partir de son code ami (sans le retirer puis le rajouter).
//!
//! Le code ami ne porte que la clé (`mcl2-`) : quand les adresses mémorisées d'un ami sont périmées (port provisoire,
//! box redémarrée), recoller son code le recontacte tout de suite, et l'endpoint retrouve ses adresses actuelles par
//! sa clé (DHT Mainline).

use std::sync::Arc;

use tauri::State;

use crate::error::user_msg;
use crate::state::AppState;

/// Refus : le code est celui de quelqu'un qui n'est pas (encore) ami.
const NOT_FRIEND_MSG: &str = "Cette personne n'est pas encore dans tes amis : envoie-lui une demande.";

impl AppState {
    /// Recontacte l'ami du code (déjà accepté) et renvoie son nom.
    pub fn friend_refresh_from_code(&self, code: &str) -> Result<String, String> {
        let (_payload, key) = self.parse_other_code(code)?;
        let friend =
            self.friends.get_friend(&key).map_err(|e| user_msg(&e))?.ok_or_else(|| NOT_FRIEND_MSG.to_string())?;
        self.backend().recontact_friend(key);
        Ok(friend.name)
    }
}

/// Recontacte un ami déjà dans la liste à partir de son code ami (« Le recontacter » dans « Ajouter un ami ») : le code est lu sans réseau, puis l'ami est sondé tout de suite ; ses adresses actuelles viennent de la DHT. Renvoie son nom. Refusé si le code est invalide, c'est le sien ou s'il n'est pas encore ami.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn friend_refresh_from_code(state: State<'_, Arc<AppState>>, code: String) -> Result<String, String> {
    state.friend_refresh_from_code(&code)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use core_lib::types::{Error, Friend, Presence, TrustLevel, VerifyCode};
    use p2p_lib::friend_code::{self, FriendCodePayload};

    use super::*;
    use crate::p2p_backend::{BoxFuture, HostManifest, P2pBackend, ProgressFn, TransferControl};
    use crate::state::lock;
    use crate::state::test_support::test_state;

    struct Rec(Mutex<Vec<String>>);

    impl P2pBackend for Rec {
        fn presence(&self, _k: &str) -> Presence {
            Presence::Offline
        }
        fn recontact_friend(&self, public_key: String) {
            lock(&self.0).push(public_key);
        }
        fn send_request(&self, _t: FriendCodePayload, _n: String) -> BoxFuture<'_, Result<VerifyCode, String>> {
            Box::pin(async { Err("non".to_string()) })
        }
        fn fetch_manifest(&self, _k: String) -> BoxFuture<'_, Result<HostManifest, String>> {
            Box::pin(async { Err("non".to_string()) })
        }
        fn receive_files(
            &self,
            _k: String,
            _id: String,
            _p: p2p_lib::transfer::plan::Plan,
            _pr: ProgressFn,
            _c: Arc<TransferControl>,
        ) -> BoxFuture<'_, Result<(), Error>> {
            Box::pin(async { Err(Error::Other("non".to_string())) })
        }
    }

    fn code_of(byte: u8) -> String {
        friend_code::encode(&FriendCodePayload { public_key: [byte; 32], token: friend_code::new_token() })
    }

    fn setup() -> (tempfile::TempDir, Arc<AppState>, Arc<Rec>) {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let rec = Arc::new(Rec(Mutex::new(vec![])));
        st.set_backend(rec.clone());
        (dir, st, rec)
    }

    fn add_friend(st: &AppState, byte: u8) -> String {
        let key = hex::encode([byte; 32]);
        st.friends
            .add_friend(&Friend { public_key: key.clone(), name: "Alex".into(), trust: TrustLevel::Ask, added_at: 1 })
            .unwrap();
        key
    }

    #[test]
    fn refuse_son_propre_code() {
        let (_d, st, rec) = setup();
        let e = st.friend_refresh_from_code(&st.friend_my_code().0).unwrap_err();
        assert!(e.contains("propre code"), "{e}");
        assert!(lock(&rec.0).is_empty());
    }

    #[test]
    fn refuse_un_code_invalide_ou_ancien() {
        let (_d, st, rec) = setup();
        assert!(st.friend_refresh_from_code("pas un code").unwrap_err().contains("code ami invalide"));
        assert!(st.friend_refresh_from_code("mcl1-aaaa-bbbb").unwrap_err().contains("ancienne version"));
        assert!(lock(&rec.0).is_empty());
    }

    #[test]
    fn refuse_quelqu_un_qui_n_est_pas_ami() {
        let (_d, st, rec) = setup();
        let e = st.friend_refresh_from_code(&code_of(0xaa)).unwrap_err();
        assert!(e.contains("pas encore dans tes amis"), "{e}");
        assert!(lock(&rec.0).is_empty());
    }

    #[test]
    fn recontacte_l_ami_et_rend_son_nom() {
        let (_d, st, rec) = setup();
        let key = add_friend(&st, 0xaa);
        assert_eq!(st.friend_refresh_from_code(&code_of(0xaa)).unwrap(), "Alex");
        assert_eq!(lock(&rec.0).clone(), vec![key]);
    }
}
