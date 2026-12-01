use super::*;
use crate::state::test_support::test_state;
use core_lib::types::VerifyCode as Vc;
use p2p_lib::friends_db::Direction;

#[tokio::test]
async fn code_invalide_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    st.auth_offline_login("Alice").unwrap();
    for bad in ["", "abc", "mcl2-zzzz", "mcl2-aaaa-bbbb"] {
        let e = st.friend_send_request(bad).await.unwrap_err();
        assert!(e.contains("code ami invalide"), "{bad} -> {e}");
    }
}

#[tokio::test]
async fn propre_code_refuse_et_backend_indisponible() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    st.auth_offline_login("Alice").unwrap();
    let mine = st.friend_my_code();
    assert!(st.friend_send_request(&mine.0).await.unwrap_err().contains("propre code"));
    // Code d'un autre : valide, mais le protocole n'est pas branché.
    let other_dir = tempfile::tempdir().unwrap();
    let (other, _) = test_state(other_dir.path());
    let e = st.friend_send_request(&other.friend_my_code().0).await.unwrap_err();
    assert!(e.contains("pas encore disponible"), "{e}");
}

#[tokio::test]
async fn mon_lien_porte_le_meme_code_et_le_meme_jeton() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    st.auth_offline_login("Alice").unwrap();
    let (code, link) = (st.friend_my_code().0, st.friend_my_link());
    assert_eq!(link, format!("cubelink://add/{code}"));
    assert_eq!(friend_code::parse(&link).unwrap(), friend_code::parse(&code).unwrap());
    // Le lien est accepté partout où le code l'est (ici : reconnu comme le propre code de l'utilisateur).
    assert!(st.friend_send_request(&link).await.unwrap_err().contains("propre code"));
    // « Générer un nouveau code » change aussi le lien.
    st.friend_regenerate_code().unwrap();
    assert_ne!(st.friend_my_link(), link);
    assert_ne!(friend_code::parse(&st.friend_my_link()).unwrap().token, friend_code::parse(&link).unwrap().token);
}

#[test]
fn lien_en_attente_repris_une_seule_fois() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(st.friend_take_pending_link(), None);
    *lock(&st.pending_link) = Some("cubelink://add/mcl2-abcd".into());
    assert_eq!(st.friend_take_pending_link().as_deref(), Some("cubelink://add/mcl2-abcd"));
    assert_eq!(st.friend_take_pending_link(), None);
}

#[test]
fn annuler_une_demande_est_idempotent_et_rejette_un_code_invalide() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let other_dir = tempfile::tempdir().unwrap();
    let (other, _) = test_state(other_dir.path());
    let code = other.friend_my_code().0;
    // Rien en cours : pas une erreur, et aussi quand on recommence.
    st.friend_cancel_request(&code).unwrap();
    st.friend_cancel_request(&code).unwrap();
    for bad in ["", "abc", "mcl2-zzzz"] {
        assert!(st.friend_cancel_request(bad).unwrap_err().contains("code ami invalide"), "{bad}");
    }
}

#[test]
fn regeneration_change_le_code_et_le_jeton() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let a = st.friend_my_code();
    assert_eq!(a, st.friend_my_code());
    let t_a = friend_code::parse(&a.0).unwrap().token;
    let b = st.friend_regenerate_code().unwrap();
    assert_ne!(a, b);
    assert_eq!(b, st.friend_my_code());
    let t_b = friend_code::parse(&b.0).unwrap().token;
    assert_ne!(t_a, t_b);
    // Persisté : un nouvel état sur le même dossier retrouve le même jeton.
    assert_eq!(std::fs::read_to_string(&st.paths.code_token_file).unwrap(), hex::encode(t_b));
    let (st2, _) = test_state(dir.path());
    assert_eq!(friend_code::parse(&st2.friend_my_code().0).unwrap().token, t_b);
}

/// Un ancien jeton long (codes `mcl1-` d'avant la DHT) ne tient pas dans un code court : il est remplacé, une fois.
#[test]
fn ancien_jeton_long_remplace_par_un_jeton_court() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    std::fs::write(&st.paths.code_token_file, hex::encode([7u8; friend_code::TOKEN_LEN])).unwrap();
    let code = st.friend_my_code().0;
    assert!(code.starts_with("mcl2-"), "{code}");
    let t = friend_code::parse(&code).unwrap().token;
    assert!(friend_code::is_short_token(&t));
    assert_eq!(std::fs::read_to_string(&st.paths.code_token_file).unwrap(), hex::encode(t));
    let (st2, _) = test_state(dir.path());
    assert_eq!(st2.friend_my_code().0, code, "stable ensuite");
}

#[test]
fn migration_de_l_ancien_fichier_epoch_donne_un_jeton_neuf() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    std::fs::write(&st.paths.legacy_epoch_file, "1700000000").unwrap();
    let t = friend_code::parse(&st.friend_my_code().0).unwrap().token;
    assert_eq!(std::fs::read_to_string(&st.paths.code_token_file).unwrap(), hex::encode(t));
    assert!(!st.paths.legacy_epoch_file.exists(), "ancien fichier supprimé");
    // Un fichier de jeton illisible est remplacé, jamais interprété.
    let dir2 = tempfile::tempdir().unwrap();
    let (st2, _) = test_state(dir2.path());
    std::fs::write(&st2.paths.code_token_file, "pas un jeton").unwrap();
    let t2 = friend_code::parse(&st2.friend_my_code().0).unwrap().token;
    assert_eq!(std::fs::read_to_string(&st2.paths.code_token_file).unwrap(), hex::encode(t2));
}

#[test]
fn regeneration_previent_le_backend_et_echec_d_ecriture_ne_change_rien() {
    use p2p_lib::friend_code::Token;
    use std::sync::Mutex;
    struct Rec(Mutex<Vec<Token>>);
    impl crate::p2p_backend::P2pBackend for Rec {
        fn presence(&self, _k: &str) -> Presence {
            Presence::Offline
        }
        fn set_code_token(&self, t: Token) {
            lock(&self.0).push(t);
        }
        fn send_request(
            &self,
            _t: FriendCodePayload,
            _n: String,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<VerifyCode, String>> {
            Box::pin(async { Err("non".to_string()) })
        }
        fn fetch_manifest(
            &self,
            _k: String,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<crate::p2p_backend::HostManifest, String>> {
            Box::pin(async { Err("non".to_string()) })
        }
        fn receive_files(
            &self,
            _k: String,
            _id: String,
            _p: p2p_lib::transfer::plan::Plan,
            _pr: crate::p2p_backend::ProgressFn,
            _c: Arc<crate::p2p_backend::TransferControl>,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<(), Error>> {
            Box::pin(async { Err(Error::Other("non".to_string())) })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let rec = Arc::new(Rec(Mutex::new(vec![])));
    st.set_backend(rec.clone());
    assert_eq!(lock(&rec.0).len(), 1, "le backend reçoit le jeton courant à son branchement");
    let before = st.friend_my_code();
    let next = st.friend_regenerate_code().unwrap();
    let sent = lock(&rec.0).clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1], friend_code::parse(&next.0).unwrap().token);
    // Disque qui refuse : le code et le jeton accepté ne changent pas, le backend n'est pas prévenu.
    std::fs::remove_file(&st.paths.code_token_file).unwrap();
    std::fs::create_dir(&st.paths.code_token_file).unwrap();
    std::fs::create_dir(st.paths.code_token_file.with_extension("tmp")).unwrap();
    let e = st.friend_regenerate_code().unwrap_err();
    assert!(e.contains("impossible d'enregistrer"), "{e}");
    assert_eq!(st.friend_my_code(), next);
    assert_ne!(before, next);
    assert_eq!(lock(&rec.0).len(), 2);
}

#[test]
fn code_d_une_ancienne_version_recoit_un_message_dedie() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    // Code v1 valide (CRC correct) : version 1, epoch u32, clé, relais vide, 0 adresse.
    let mut buf = vec![1u8, 0, 0, 0, 7];
    buf.extend_from_slice(&[5; 32]);
    buf.extend_from_slice(&[0, 0]);
    let mut crc = 0xFFFF_FFFFu32;
    for &b in &buf {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    buf.extend_from_slice(&(!crc).to_be_bytes());
    // Base32 minuscule sans remplissage (RFC 4648).
    let alphabet = b"abcdefghijklmnopqrstuvwxyz234567";
    let bits: String = buf.iter().map(|b| format!("{b:08b}")).collect();
    let body: String = bits
        .as_bytes()
        .chunks(5)
        .map(|c| {
            let v = c.iter().fold(0usize, |acc, &x| acc << 1 | usize::from(x == b'1')) << (5 - c.len());
            alphabet[v] as char
        })
        .collect();
    let code = format!("mcl1-{body}");
    let e = st.check_friend_code(&code).unwrap_err();
    assert_eq!(e, friend_code::LEGACY_CODE_MSG);
    assert!(e.contains("ancienne version") && e.contains("mettre l'application à jour"));
}

#[tokio::test]
async fn demandes_acceptation_refus() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let mk = |c: char, n: &str| FriendRequest {
        public_key: c.to_string().repeat(64),
        name: n.into(),
        verify_code: Vc("3F9A · C21B · 77D0 · 5E14".into()),
        received_at: 10,
    };
    for (c, n) in [('a', "Bob"), ('b', "Carl"), ('c', "Dan")] {
        st.friends.upsert_request(&mk(c, n), Direction::In).unwrap();
    }
    let page = st.friend_requests(0, 2, None).unwrap();
    assert_eq!((page.items.len(), page.total), (2, 3));
    assert_eq!(st.friend_requests(0, 10, Some("Ca".into())).unwrap().total, 1);
    st.friend_accept(&"a".repeat(64)).await.unwrap();
    assert_eq!(st.friend_list().unwrap().len(), 1);
    assert_eq!(st.friend_list().unwrap()[0].presence, Presence::Offline);
    st.friend_refuse(&"b".repeat(64)).await.unwrap();
    assert_eq!(st.friend_refuse_all().await.unwrap(), 1);
    assert!(st.friend_accept("pas-une-cle").await.is_err());
}

fn add_friend(st: &AppState, c: char) -> String {
    let key = c.to_string().repeat(64);
    st.friends
        .add_friend(&Friend {
            public_key: key.clone(),
            name: format!("Ami-{c}"),
            trust: core_lib::types::TrustLevel::Ask,
            added_at: 1,
        })
        .unwrap();
    key
}

#[tokio::test]
async fn retrait_d_un_ami_oublie_tout_ce_qui_venait_de_lui() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    let (a, b) = (add_friend(&st, 'a'), add_friend(&st, 'b'));
    let bytes = |c: u8| [c; 32];
    st.friends
        .set_friend_addr(&a, &p2p_lib::friends_db::PeerAddr { relay: None, addrs: vec!["1.2.3.4:5".into()] })
        .unwrap();
    st.access.allow_friend(&bytes(0xaa), crate::guest_pass::PassOrigin::Invite);
    st.access.allow_friend(&bytes(0xbb), crate::guest_pass::PassOrigin::Invite);
    st.last_seen.touch(&a, 5000);
    st.last_seen.touch(&b, 5000);
    for k in [&a, &b] {
        st.invite_received(
            k,
            p2p_lib::invite::InviteMessage {
                world_name: "M".into(),
                minecraft: "1.21.1".into(),
                expires_at: now_secs() + 60,
                revoke: false,
                pack: None,
                icon: None,
            },
        );
        st.join_request_received(k);
    }
    st.friends
        .upsert_request(
            &FriendRequest {
                public_key: a.clone(),
                name: "Ami-a".into(),
                verify_code: Vc("3F9A · C21B · 77D0 · 5E14".into()),
                received_at: 1,
            },
            Direction::In,
        )
        .unwrap();

    st.friend_remove(&a).unwrap();

    assert!(!st.friends.is_friend(&a).unwrap());
    assert_eq!(st.friends.get_friend_addr(&a).unwrap(), None, "adresse oubliée");
    assert!(!st.access.contains(&bytes(0xaa)), "accès d'invité révoqué");
    assert!(st.access.contains(&bytes(0xbb)), "l'autre ami n'est pas touché");
    assert_eq!(st.last_seen.get(&a), None);
    assert_eq!(st.last_seen.get(&b), Some(5000));
    assert_eq!(st.friend_invites().iter().map(|i| i.public_key.clone()).collect::<Vec<_>>(), std::slice::from_ref(&b));
    assert_eq!(
        st.friend_join_requests().iter().map(|r| r.public_key.clone()).collect::<Vec<_>>(),
        std::slice::from_ref(&b)
    );
    assert_eq!(st.friend_requests(0, 10, None).unwrap().total, 0);
    let list = st.friend_list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].friend.public_key, b);
    assert!(events.lock().unwrap().iter().any(|(n, _)| n == "friend://invites"));
}

#[test]
fn retrait_idempotent_et_cle_invalide_refusee() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let a = add_friend(&st, 'a');
    st.friend_remove(&a).unwrap();
    st.friend_remove(&a).unwrap();
    st.friend_remove(&"c".repeat(64)).unwrap();
    assert!(st.friend_remove("pas-une-cle").unwrap_err().contains("invalide"));
    assert!(st.friend_remove(&"A".repeat(64)).is_err(), "majuscules refusées comme ailleurs");
}

#[test]
fn confiance_ami_reglable_idempotente_et_validee() {
    use core_lib::types::TrustLevel::{Always, Ask};
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let a = add_friend(&st, 'a');
    assert_eq!(st.friend_list().unwrap()[0].friend.trust, Ask, "refus par défaut");
    st.friend_set_trust(&a, Always).unwrap();
    st.friend_set_trust(&a, Always).unwrap();
    assert_eq!(st.friend_list().unwrap()[0].friend.trust, Always);
    st.friend_set_trust(&a, Ask).unwrap();
    assert_eq!(st.friend_list().unwrap()[0].friend.trust, Ask);
    assert!(st.friend_set_trust(&"c".repeat(64), Always).unwrap_err().contains("inconnu"));
    assert!(st.friend_set_trust("pas-une-cle", Always).unwrap_err().contains("invalide"));
    // Retirer puis ré-ajouter l'ami : la confiance ne survit pas.
    st.friend_set_trust(&a, Always).unwrap();
    st.friend_remove(&a).unwrap();
    let a = add_friend(&st, 'a');
    assert_eq!(st.friends.get_friend(&a).unwrap().unwrap().trust, Ask);
}

#[test]
fn retrait_garde_l_acces_de_groupe() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let a = add_friend(&st, 'a');
    let g = p2p_lib::hearth::model::GroupId([1; 16]);
    st.access.allow_friend(&[0xaa; 32], crate::guest_pass::PassOrigin::Invite);
    st.access.allow_members(g, [[0xaa; 32]]);
    st.friend_remove(&a).unwrap();
    assert!(st.access.contains(&[0xaa; 32]), "il reste membre du groupe");
    assert!(!st.access.allows(&crate::authz::SessionTarget::Solo, &[0xaa; 32]));
}
