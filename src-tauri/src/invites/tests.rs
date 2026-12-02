use super::*;
use crate::commands_host::HostState;
use crate::p2p_backend::{BoxFuture, P2pBackend, ProgressFn, TransferControl};
use crate::state::test_support::test_state;
use core_lib::types::{Error, Friend, Loader, LoaderSpec, Presence, TrustLevel, VerifyCode};
use p2p_lib::friend_code::FriendCodePayload;
use p2p_lib::transfer::plan::Plan;
use std::sync::Mutex;

fn key(n: u8) -> String {
    hex::encode([n; 32])
}

fn add_friend(st: &AppState, n: u8, name: &str) {
    st.friends
        .add_friend(&Friend { public_key: key(n), name: name.into(), trust: TrustLevel::Ask, added_at: 1 })
        .unwrap();
}

fn msg(world: &str, ttl: i64) -> InviteMessage {
    InviteMessage {
        world_name: world.into(),
        minecraft: "1.21.1".into(),
        expires_at: now_secs() + ttl,
        revoke: false,
        pack: None,
        icon: None,
    }
}

fn names(events: &crate::state::test_support::Events, ev: &str) -> usize {
    lock(events).iter().filter(|(n, _)| n == ev).count()
}

#[tokio::test]
async fn modpack_et_icone_controlee_a_la_reception() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _events) = test_state(dir.path());
    add_friend(&st, 1, "Alice");
    add_friend(&st, 2, "Bob");
    // PNG 1×1 valide.
    let png = B64
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
        .unwrap();
    st.invite_received(
        &key(1),
        InviteMessage { pack: Some("ATM10 Sky".into()), icon: Some(B64.encode(&png)), ..msg("Îles", 60) },
    );
    st.invite_received(&key(2), InviteMessage { icon: Some(B64.encode(b"pas un png")), ..msg("Base", 60) });
    let q = st.friend_invites();
    assert_eq!(q[0].pack.as_deref(), Some("ATM10 Sky"));
    assert!(q[0].world_icon.as_deref().is_some_and(|u| u.starts_with("data:image/png;base64,")));
    assert_eq!((q[1].pack.as_deref(), q[1].world_icon.as_deref()), (None, None));
}

#[tokio::test]
async fn reception_remplacement_dismiss_et_evenements() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    add_friend(&st, 1, "Alice");
    add_friend(&st, 2, "Bob");
    st.invite_received(&key(1), msg("Monde A", 60));
    let q = st.friend_invites();
    assert_eq!(q.len(), 1);
    assert_eq!(
        (q[0].name.as_str(), q[0].world_name.as_str(), q[0].public_key.as_str()),
        ("Alice", "Monde A", key(1).as_str())
    );
    // Événement `friend://invite` : payload = Invite sérialisé avec les noms de champs du contrat.
    let first = lock(&events).iter().find(|(n, _)| n == "friend://invite").unwrap().1.clone();
    for f in ["id", "public_key", "name", "world_name", "minecraft", "received_at", "expires_at"] {
        assert!(first.get(f).is_some(), "champ {f}");
    }
    // Même ami : remplace.
    st.invite_received(&key(1), msg("Monde A2", 60));
    st.invite_received(&key(2), msg("Monde B", 60));
    let q = st.friend_invites();
    assert_eq!(q.iter().map(|i| i.world_name.as_str()).collect::<Vec<_>>(), ["Monde A2", "Monde B"]);
    // Non-ami ignoré ; message déjà échu ignoré.
    st.invite_received(&key(9), msg("Inconnu", 60));
    st.invite_received(&key(1), msg("Echu", -5));
    assert_eq!(st.friend_invites().len(), 2);
    assert_eq!(names(&events, "friend://invite"), 3);
    // Dismiss : un événement `friend://invites` de plus, id inconnu sans effet.
    let before = names(&events, "friend://invites");
    let id = q[0].id.clone();
    st.friend_invite_dismiss(&id);
    st.friend_invite_dismiss("nope");
    assert_eq!(st.friend_invites().len(), 1);
    assert_eq!(names(&events, "friend://invites"), before + 1);
    let last = lock(&events).iter().rev().find(|(n, _)| n == "friend://invites").unwrap().1.clone();
    assert_eq!(last.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn expiration_plafonnee_et_purge() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    add_friend(&st, 1, "Alice");
    // Une échéance lointaine est ramenée à la durée de vie maximale.
    st.invite_received(&key(1), msg("Monde", 24 * 3600));
    let inv = st.friend_invites().remove(0);
    assert!(inv.expires_at - inv.received_at <= INVITE_TTL.as_secs() as i64);
    let before = names(&events, "friend://invites");
    st.invites_purge_expired(inv.expires_at - 1);
    assert_eq!(st.friend_invites().len(), 1);
    st.invites_purge_expired(inv.expires_at);
    assert!(st.friend_invites().is_empty());
    assert_eq!(names(&events, "friend://invites"), before + 1);
}

#[tokio::test]
async fn expiration_par_minuteur() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    add_friend(&st, 1, "Alice");
    st.invite_received(&key(1), msg("Monde", 1));
    assert_eq!(lock(&st.invites).len(), 1);
    for _ in 0..40 {
        if lock(&st.invites).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(lock(&st.invites).is_empty(), "purgée par le minuteur");
    assert!(names(&events, "friend://invites") >= 2);
}

#[tokio::test]
async fn annulation_de_l_ami_purge_ses_invitations() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    add_friend(&st, 1, "Alice");
    add_friend(&st, 2, "Bob");
    st.invite_received(&key(1), msg("A", 60));
    st.invite_received(&key(2), msg("B", 60));
    st.invite_received(&key(1), InviteMessage::revocation());
    let q = st.friend_invites();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].public_key, key(2));
}

#[derive(Default)]
struct Rec(Mutex<Vec<(String, InviteMessage)>>);
impl P2pBackend for Rec {
    fn presence(&self, _k: &str) -> Presence {
        Presence::Online
    }
    fn send_request(&self, _t: FriendCodePayload, _n: String) -> BoxFuture<'_, Result<VerifyCode, String>> {
        Box::pin(async { Err("x".into()) })
    }
    fn fetch_manifest(&self, _k: String) -> BoxFuture<'_, Result<crate::p2p_backend::HostManifest, String>> {
        Box::pin(async { Err("x".into()) })
    }
    fn send_invite(&self, k: String, m: InviteMessage) -> BoxFuture<'_, Result<(), String>> {
        self.0.lock().unwrap().push((k, m));
        Box::pin(async { Ok(()) })
    }
    fn receive_files(
        &self,
        _k: String,
        _i: String,
        _p: Plan,
        _pr: ProgressFn,
        _c: Arc<TransferControl>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn envoi_refuse_sans_monde_ouvert_puis_envoye_limite_et_annule_a_l_arret() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let rec = Arc::new(Rec::default());
    st.set_backend(rec.clone());
    add_friend(&st, 1, "Alice");
    let inst = st
        .instances
        .create("Mon Monde", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
        .unwrap();

    // Rien de partagé.
    let e = st.friend_invite(&key(1)).await.unwrap_err();
    assert!(e.contains("monde"), "{e}");
    // Partage de fichiers seulement (monde pas encore ouvert) : refusé aussi.
    *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: None });
    assert!(st.friend_invite(&key(1)).await.unwrap_err().contains("monde"));
    // Monde ouvert, mais ami inconnu.
    *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: Some(54321) });
    assert!(st.friend_invite(&key(7)).await.unwrap_err().contains("inconnu"));
    assert!(rec.0.lock().unwrap().is_empty());

    st.friend_invite(&key(1)).await.unwrap();
    {
        let sent = rec.0.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            (sent[0].0.as_str(), sent[0].1.world_name.as_str(), sent[0].1.minecraft.as_str()),
            (key(1).as_str(), "Mon Monde", "1.21.1")
        );
        assert!(!sent[0].1.revoke);
    }
    // Anti-spam côté émetteur.
    // Invitation encore en attente : refusée avant même l'anti-spam.
    assert!(st.friend_invite(&key(1)).await.unwrap_err().contains("déjà envoyée"));
    assert_eq!(rec.0.lock().unwrap().len(), 1);

    // Arrêt du partage : annulation envoyée à l'ami invité.
    st.host_stop_sharing();
    for _ in 0..50 {
        if rec.0.lock().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let sent = rec.0.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].1.revoke && sent[1].0 == key(1));
}

#[tokio::test]
async fn annonce_automatique_aux_amis_en_ligne_une_fois_le_monde_ouvert() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let rec = Arc::new(Rec::default());
    st.set_backend(rec.clone());
    add_friend(&st, 1, "Alice");
    add_friend(&st, 2, "Bob");
    let inst = st
        .instances
        .create("ATM10 Sky", "1.21.1", LoaderSpec { loader: Loader::NeoForge, version: "21.1.1".into() }, 0)
        .unwrap();
    let mut sent = std::collections::HashMap::new();

    // Partage prêt mais monde pas encore ouvert : rien n'est annoncé.
    *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: None });
    st.announce_world(&mut sent).await;
    assert!(rec.0.lock().unwrap().is_empty());

    // Monde ouvert, mais « inviter tous mes amis » désactivé (défaut) : personne n'est invité d'office.
    *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: Some(54321) });
    assert!(!lock(&st.settings).open_to_all_friends);
    st.announce_world(&mut sent).await;
    assert!(rec.0.lock().unwrap().is_empty());
    assert!(!st.access.contains(&[1; 32]));

    // Réglage activé : chaque ami en ligne reçoit une invitation, une seule fois.
    lock(&st.settings).open_to_all_friends = true;
    st.announce_world(&mut sent).await;
    st.announce_world(&mut sent).await;
    {
        let got = rec.0.lock().unwrap();
        let mut keys: Vec<_> = got.iter().map(|(k, _)| k.clone()).collect();
        keys.sort();
        assert_eq!(keys, vec![key(1), key(2)]);
        assert!(got.iter().all(|(_, m)| !m.revoke && m.pack.as_deref() == Some("ATM10 Sky")));
    }

    // Monde quitté : plus d'annonce, et la table des envois est vidée pour réinviter dès la réouverture.
    st.host_world_closed(&inst.id);
    assert!(lock(&st.invites_sent).is_empty());
    let n = rec.0.lock().unwrap().len();
    st.announce_world(&mut sent).await;
    assert!(sent.is_empty(), "table d'annonce vidée");
    // Les révocations partent au mieux en tâche de fond ; aucune nouvelle invitation.
    for _ in 0..50 {
        if rec.0.lock().unwrap().len() >= n + 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(rec.0.lock().unwrap().iter().skip(n).all(|(_, m)| m.revoke), "seules des révocations sont envoyées");

    // Réouverture rapide (moins de 4 min) : les amis sont réinvités aussitôt.
    let n = rec.0.lock().unwrap().len();
    *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: Some(54999) });
    // Anti-spam de l'émetteur : on laisse l'intervalle minimal passer en vidant la table.
    lock(&st.invites_sent).clear();
    st.announce_world(&mut sent).await;
    let got = rec.0.lock().unwrap();
    assert_eq!(got.iter().skip(n).filter(|(_, m)| !m.revoke).count(), 2);
}

#[tokio::test]
async fn inviter_ouvre_l_acces_et_l_arret_du_partage_le_retire() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let rec = Arc::new(Rec::default());
    st.set_backend(rec.clone());
    add_friend(&st, 1, "Alice");
    add_friend(&st, 2, "Bob");
    let inst = st
        .instances
        .create("Mon Monde", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
        .unwrap();
    *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: Some(54321) });

    assert!(!st.access.contains(&[1; 32]));
    st.friend_invite(&key(1)).await.unwrap();
    assert!(st.access.contains(&[1; 32]), "l'invité a accès à la partie");
    assert!(!st.access.contains(&[2; 32]), "les autres amis non");

    // Une invitation refusée (anti-spam) ne donne rien à un autre ami ; une erreur d'envoi reprend l'accès donné.
    assert!(st.friend_invite(&key(7)).await.is_err());
    assert!(!st.access.contains(&[7; 32]));

    st.host_stop_sharing();
    assert!(!st.access.contains(&[1; 32]), "accès vidé à l'arrêt du partage");
}

#[tokio::test]
async fn demandes_a_rejoindre_file_evenements_et_nettoyage() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    add_friend(&st, 1, "Alice");
    add_friend(&st, 2, "Bob");
    st.join_request_received(&key(1));
    st.join_request_received(&key(9)); // non-ami : ignoré
    st.join_request_received(&key(2));
    st.join_request_received(&key(1)); // même ami : remplace
    let q = st.friend_join_requests();
    assert_eq!(q.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Bob", "Alice"]);
    assert!(q.iter().all(|r| r.expires_at > r.received_at));
    assert_eq!(names(&events, "friend://join_request"), 3);
    let first = lock(&events).iter().find(|(n, _)| n == "friend://join_request").unwrap().1.clone();
    for f in ["public_key", "name", "received_at", "expires_at"] {
        assert!(first.get(f).is_some(), "champ {f}");
    }
    let before = names(&events, "friend://join_requests");
    st.join_request_ended(&key(1));
    st.join_request_ended(&key(1)); // déjà retirée : sans effet ni événement
    assert_eq!(names(&events, "friend://join_requests"), before + 1);
    assert_eq!(st.friend_join_requests().len(), 1);
    st.join_requests_clear();
    assert!(st.friend_join_requests().is_empty());
    let last = lock(&events).iter().rev().find(|(n, _)| n == "friend://join_requests").unwrap().1.clone();
    assert_eq!(last.as_array().unwrap().len(), 0);
    // Sans backend réel, répondre à une demande échoue clairement ; un inconnu aussi.
    assert!(st.friend_join_request_answer(&key(2), true).unwrap_err().contains("plus valable"));
    assert!(st.friend_join_request_answer(&key(9), true).unwrap_err().contains("inconnu"));
}
