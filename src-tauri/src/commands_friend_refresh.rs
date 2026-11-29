//! Rafraîchir les adresses d'un ami à partir de son code ami actuel (sans le retirer puis le rajouter).
//!
//! Sans relais ni annuaire, un ami n'est joignable qu'aux adresses mémorisées. Quand elles sont périmées des deux
//! côtés (port provisoire, box redémarrée), plus personne ne se voit : le code ami actuel de l'autre porte ses
//! adresses du moment, on les reprend ici.

use std::net::SocketAddr;
use std::sync::Arc;

use tauri::State;

use crate::error::user_msg;
use crate::state::AppState;

/// Refus : le code est celui de quelqu'un qui n'est pas (encore) ami.
const NOT_FRIEND_MSG: &str = "Cette personne n'est pas encore dans tes amis : envoie-lui une demande.";

impl AppState {
    /// Reprend les adresses du code ami d'un ami déjà accepté et le recontacte. Renvoie son nom.
    pub fn friend_refresh_from_code(&self, code: &str) -> Result<String, String> {
        let (payload, key) = self.parse_other_code(code)?;
        let friend = self.friends.get_friend(&key).map_err(|e| user_msg(&e))?.ok_or_else(|| NOT_FRIEND_MSG.to_string())?;
        // Un code court (`mcl2-`) ne porte aucune adresse : l'ami est alors sondé, la DHT donne ses adresses.
        let addrs: Vec<SocketAddr> = payload.addrs.iter().filter_map(|a| a.parse().ok()).filter(is_usable_addr).collect();
        self.backend().refresh_friend_addrs(key, addrs);
        Ok(friend.name)
    }
}

/// Adresse qu'un pair peut réellement écouter : ni port 0, ni adresse non spécifiée, multicast ou diffusion.
fn is_usable_addr(addr: &SocketAddr) -> bool {
    let ip = addr.ip();
    let broadcast = matches!(ip, std::net::IpAddr::V4(v4) if v4.is_broadcast());
    addr.port() != 0 && !ip.is_unspecified() && !ip.is_multicast() && !broadcast
}

/// Met à jour les adresses d'un ami déjà dans la liste à partir de son code ami actuel (« Mettre à jour ses adresses » dans « Ajouter un ami ») : le code est lu sans réseau, ses adresses remplacent en tête celles mémorisées, puis l'ami est sondé tout de suite. Un code court (`mcl2-`), sans adresse, déclenche seulement la sonde : ses adresses viennent de la DHT. Renvoie son nom. Refusé si le code est invalide, c'est le sien ou s'il n'est pas encore ami.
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

    type Calls = Mutex<Vec<(String, Vec<SocketAddr>)>>;
    struct Rec(Calls);

    impl P2pBackend for Rec {
        fn presence(&self, _k: &str) -> Presence {
            Presence::Offline
        }
        fn refresh_friend_addrs(&self, public_key: String, addrs: Vec<SocketAddr>) {
            lock(&self.0).push((public_key, addrs));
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

    fn code_of(byte: u8, addrs: &[&str]) -> String {
        friend_code::encode(&FriendCodePayload {
            public_key: [byte; 32],
            token: [9; 16],
            relay: None,
            addrs: addrs.iter().map(ToString::to_string).collect(),
        })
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
        st.friends.add_friend(&Friend { public_key: key.clone(), name: "Alex".into(), trust: TrustLevel::Ask, added_at: 1 }).unwrap();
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
    fn refuse_un_code_invalide() {
        let (_d, st, _rec) = setup();
        assert!(st.friend_refresh_from_code("pas un code").unwrap_err().contains("code ami invalide"));
    }

    #[test]
    fn refuse_quelqu_un_qui_n_est_pas_ami() {
        let (_d, st, rec) = setup();
        let e = st.friend_refresh_from_code(&code_of(0xaa, &["192.0.2.1:4000"])).unwrap_err();
        assert!(e.contains("pas encore dans tes amis"), "{e}");
        assert!(lock(&rec.0).is_empty());
    }

    #[test]
    fn code_sans_adresse_sonde_l_ami_par_la_dht() {
        let (_d, st, rec) = setup();
        let key = add_friend(&st, 0xaa);
        assert_eq!(st.friend_refresh_from_code(&code_of(0xaa, &[])).unwrap(), "Alex");
        assert_eq!(lock(&rec.0).clone(), vec![(key, vec![])]);
    }

    #[test]
    fn ecarte_les_adresses_inutilisables() {
        let (_d, st, rec) = setup();
        let key = add_friend(&st, 0xaa);
        let junk = ["0.0.0.0:4000", "[::]:4000", "192.0.2.1:0", "224.0.0.1:4000", "[ff02::1]:4000", "255.255.255.255:4000"];
        let mut addrs: Vec<&str> = junk.to_vec();
        addrs.push("192.0.2.1:4000");
        st.friend_refresh_from_code(&code_of(0xaa, &addrs)).unwrap();
        assert_eq!(lock(&rec.0).clone(), vec![(key, vec!["192.0.2.1:4000".parse().unwrap()])]);
    }

    #[test]
    fn transmet_les_adresses_du_code_au_backend_et_rend_le_nom() {
        let (_d, st, rec) = setup();
        let key = add_friend(&st, 0xaa);
        let name = st.friend_refresh_from_code(&code_of(0xaa, &["192.0.2.1:4000", "[2001:db8::1]:4000", "pas-une-adresse"])).unwrap();
        assert_eq!(name, "Alex");
        let calls = lock(&rec.0).clone();
        let expected: Vec<SocketAddr> = vec!["192.0.2.1:4000".parse().unwrap(), "[2001:db8::1]:4000".parse().unwrap()];
        assert_eq!(calls, vec![(key, expected)]);
    }
}
