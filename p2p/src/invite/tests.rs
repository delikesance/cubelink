use super::*;

use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::RelayMode;

struct Friends(Mutex<Vec<PeerKey>>);
impl FriendLookup for Friends {
    fn friend_keys(&self) -> Vec<PeerKey> {
        self.0.lock().unwrap().clone()
    }
    fn is_friend(&self, key: &PeerKey) -> bool {
        self.0.lock().unwrap().contains(key)
    }
}

type Got = Arc<Mutex<Vec<(PeerKey, InviteMessage)>>>;

async fn ep() -> Endpoint {
    Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap()
}

fn msg(world: &str) -> InviteMessage {
    InviteMessage {
        world_name: world.into(),
        minecraft: "1.21.1".into(),
        expires_at: 1_900_000_000,
        revoke: false,
        pack: None,
        icon: None,
    }
}

/// Serveur A (amis : `friends`), reçoit dans `Got`.
async fn server(friends: Vec<PeerKey>, interval: Duration) -> (Endpoint, Router, Got) {
    let ep_a = ep().await;
    let got: Got = Arc::default();
    let g2 = Arc::clone(&got);
    let sink: InviteSink = Arc::new(move |k, m| g2.lock().unwrap().push((k, m)));
    let h = InviteHandler::with_interval(Arc::new(Friends(Mutex::new(friends))), sink, interval);
    let router = Router::builder(ep_a.clone()).accept(INVITE_ALPN, h).spawn();
    (ep_a, router, got)
}

#[test]
fn parse_borne_et_valide() {
    assert!(parse_invite(br#"{"world_name":"Monde","minecraft":"1.21.1","expires_at":5}"#).is_ok());
    assert!(parse_invite(b"pas du json").is_err());
    assert!(parse_invite(br#"{"world_name":"","minecraft":"1.21.1","expires_at":5}"#).is_err());
    assert!(parse_invite(br#"{"world_name":"a\u0000b","minecraft":"1.21.1","expires_at":5}"#).is_err());
    assert!(parse_invite(br#"{"world_name":"x","minecraft":"1.21.1"}"#).is_err());
    let big = vec![b' '; MAX_INVITE_BYTES + 1];
    assert!(parse_invite(&big).is_err());
    let long = format!(r#"{{"world_name":"{}","minecraft":"1","expires_at":5}}"#, "a".repeat(65));
    assert!(parse_invite(long.as_bytes()).is_err());
}

#[tokio::test]
async fn ami_accepte_emetteur_identifie_par_la_connexion() {
    let ep_b = ep().await;
    let (ep_a, router, got) = server(vec![*ep_b.id().as_bytes()], Duration::from_millis(0)).await;
    send_invite(&ep_b, ep_a.addr(), &msg("Monde")).await.unwrap();
    let g = got.lock().unwrap().clone();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].0, *ep_b.id().as_bytes());
    assert_eq!(g[0].1, msg("Monde"));
    router.shutdown().await.unwrap();
}

#[test]
fn pack_et_icone_optionnels_et_bornes() {
    let m = parse_invite(br#"{"world_name":"M","minecraft":"1","expires_at":5,"pack":"ATM10","icon":"iVBORw0KGgo="}"#)
        .unwrap();
    assert_eq!((m.pack.as_deref(), m.icon.as_deref()), (Some("ATM10"), Some("iVBORw0KGgo=")));
    assert!(parse_invite(br#"{"world_name":"M","minecraft":"1","expires_at":5,"icon":"pas du base64 !"}"#).is_err());
    assert!(parse_invite(br#"{"world_name":"M","minecraft":"1","expires_at":5,"pack":""}"#).is_err());
    // Sans les champs optionnels, le JSON reste celui des versions précédentes.
    assert_eq!(
        serde_json::to_string(&msg("M")).unwrap(),
        r#"{"world_name":"M","minecraft":"1.21.1","expires_at":1900000000}"#
    );
}

/// Ancien récepteur : lit au plus 1 Kio et ne connaît pas l'icône.
#[derive(Debug, Clone)]
struct Legacy(Got);
impl ProtocolHandler for Legacy {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        if let Ok((mut send, mut recv)) = conn.accept_bi().await {
            if let Ok(bytes) = recv.read_to_end(LEGACY_INVITE_BYTES).await {
                if let Ok(m) = parse_invite(&bytes) {
                    self.0.lock().unwrap().push(([0; 32], m));
                    let _ = send.write_all(&[ACK]).await;
                    let _ = send.finish();
                    let _ = timeout(IO_TIMEOUT, conn.closed()).await;
                    return Ok(());
                }
            }
        }
        conn.close(CLOSE_BAD.into(), b"");
        Ok(())
    }
}

#[tokio::test]
async fn ancienne_version_recoit_sans_icone() {
    let ep_a = ep().await;
    let got: Got = Arc::default();
    let router = Router::builder(ep_a.clone()).accept(INVITE_ALPN, Legacy(Arc::clone(&got))).spawn();
    let ep_b = ep().await;
    let with_icon = InviteMessage { pack: Some("ATM10".into()), icon: Some("A".repeat(4000)), ..msg("Monde") };
    send_invite(&ep_b, ep_a.addr(), &with_icon).await.unwrap();
    let g = got.lock().unwrap().clone();
    assert_eq!(g.len(), 1);
    assert_eq!((g[0].1.icon.as_deref(), g[0].1.pack.as_deref()), (None, Some("ATM10")));
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn non_ami_refuse() {
    let ep_c = ep().await;
    let (ep_a, router, got) = server(vec![], Duration::from_millis(0)).await;
    assert!(send_invite(&ep_c, ep_a.addr(), &msg("Monde")).await.is_err());
    assert!(got.lock().unwrap().is_empty());
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn message_trop_gros_ou_invalide_rejete() {
    let ep_b = ep().await;
    let (ep_a, router, got) = server(vec![*ep_b.id().as_bytes()], Duration::from_millis(0)).await;
    for payload in [
        vec![b'x'; MAX_INVITE_BYTES + 10],
        b"{pas du json".to_vec(),
        br#"{"world_name":"","minecraft":"1","expires_at":1}"#.to_vec(),
    ] {
        let conn = ep_b.connect(ep_a.addr(), INVITE_ALPN).await.unwrap();
        let (mut s, mut r) = conn.open_bi().await.unwrap();
        let _ = s.write_all(&payload).await;
        let _ = s.finish();
        let mut ack = [0u8; 1];
        assert!(r.read_exact(&mut ack).await.is_err(), "aucun accusé pour un message refusé");
        conn.close(0u32.into(), b"");
    }
    assert!(got.lock().unwrap().is_empty());
    // L'émetteur local refuse aussi un message trop gros.
    let huge = InviteMessage { world_name: "a".repeat(2000), ..msg("x") };
    assert!(send_invite(&ep_b, ep_a.addr(), &huge).await.is_err());
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn annulation_non_limitee_et_sans_texte() {
    let ep_b = ep().await;
    let (ep_a, router, got) = server(vec![*ep_b.id().as_bytes()], Duration::from_secs(60)).await;
    send_invite(&ep_b, ep_a.addr(), &msg("Un")).await.unwrap();
    send_invite(&ep_b, ep_a.addr(), &InviteMessage::revocation()).await.unwrap();
    let g = got.lock().unwrap().clone();
    assert_eq!(g.len(), 2);
    assert!(g[1].1.revoke);
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn limite_de_debit_par_ami() {
    let ep_b = ep().await;
    let (ep_a, router, got) = server(vec![*ep_b.id().as_bytes()], Duration::from_millis(400)).await;
    send_invite(&ep_b, ep_a.addr(), &msg("Un")).await.unwrap();
    assert!(send_invite(&ep_b, ep_a.addr(), &msg("Deux")).await.is_err(), "trop rapide");
    assert_eq!(got.lock().unwrap().len(), 1);
    tokio::time::sleep(Duration::from_millis(500)).await;
    send_invite(&ep_b, ep_a.addr(), &msg("Trois")).await.unwrap();
    let g = got.lock().unwrap().clone();
    assert_eq!(g.iter().map(|(_, m)| m.world_name.as_str()).collect::<Vec<_>>(), ["Un", "Trois"]);
    router.shutdown().await.unwrap();
}
