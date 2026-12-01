//! Outils partagés des tests d'intégration : un nœud (AppState + IrohBackend) en loopback, relais désactivé.
#![allow(dead_code)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use core_lib::types::{Loader, LoaderSpec, TransferProgress};
use cubelink_app::iroh_backend::{start_app, IrohBackend, IrohOptions};
use cubelink_app::state::{AppState, EventSink};
use p2p_lib::presence::PresenceConfig;
use p2p_lib::relay::Lookup;

pub type Events = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

pub struct Node {
    pub st: Arc<AppState>,
    pub be: Arc<IrohBackend>,
    pub events: Events,
}

impl Node {
    /// Sonde de présence quasi inactive (1 h) : les tests pilotent la présence eux-mêmes.
    pub async fn start(root: &Path, name: &str) -> Node {
        Node::start_with(root, name, Duration::from_secs(3600)).await
    }

    /// Démarre (ou redémarre, avec le même dossier : même identité, même base d'amis) avec l'intervalle de sonde donné.
    pub async fn start_with(root: &Path, name: &str, presence_interval: Duration) -> Node {
        Node::start_opts(root, name, presence_interval, Lookup::Dir(test_lookup_dir())).await
    }

    /// Avec la DHT Mainline (réseau réel) : code ami court, adresses publiées et cherchées sur Internet.
    pub async fn start_dht(root: &Path, name: &str) -> Node {
        Node::start_opts(root, name, Duration::from_secs(3600), Lookup::Dht).await
    }

    async fn start_opts(root: &Path, name: &str, presence_interval: Duration, lookup: Lookup) -> Node {
        let events: Events = Arc::default();
        let ev = events.clone();
        let sink: EventSink = Arc::new(move |n, v| ev.lock().unwrap().push((n.to_string(), v)));
        let opts = IrohOptions {
            portmap: false,
            lookup,
            presence: PresenceConfig {
                interval: presence_interval,
                timeout: Duration::from_secs(2),
                failures_to_offline: 2,
                max_concurrent: 4,
            },
            ..IrohOptions::default()
        };
        // Le magasin de blobs libère son verrou de façon asynchrone après l'arrêt : on réessaie brièvement.
        let mut tries = 0;
        let (st, be) = loop {
            match start_app(root, sink.clone(), opts.clone()).await {
                Ok(v) => break v,
                Err(e) if e.contains("already open") && tries < 50 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e) => panic!("{e}"),
            }
        };
        st.auth_offline_login(name).unwrap();
        st.skip_game_install.store(true, std::sync::atomic::Ordering::SeqCst);
        Node { st, be, events }
    }

    pub fn key(&self) -> String {
        self.st.identity.public_key_hex()
    }

    pub fn count(&self, ev: &str) -> usize {
        self.events.lock().unwrap().iter().filter(|(n, _)| n == ev).count()
    }

    pub fn progress(&self) -> Vec<TransferProgress> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "transfer://progress")
            .map(|(_, v)| serde_json::from_value(v.clone()).unwrap())
            .collect()
    }
}

pub async fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    for _ in 0..secs * 10 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("délai dépassé : {what}");
}

/// A et B deviennent amis (A demande, B accepte).
pub async fn befriend(a: &Node, b: &Node) {
    a.st.friend_send_request(&b.st.friend_my_code().0).await.unwrap();
    wait_for("demande chez B", 20, || b.st.friend_requests(0, 10, None).unwrap().total == 1).await;
    b.st.friend_accept(&a.key()).await.unwrap();
    wait_for("ami chez A", 20, || a.st.friends.is_friend(&b.key()).unwrap()).await;
}

/// Instance vanilla « Monde » de l'hôte avec un mod de 5 000 octets ; renvoie son identifiant.
pub fn world(host: &Node) -> String {
    let inst = host
        .st
        .instances
        .create("Monde", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
        .unwrap();
    let gd = host.st.instances.game_dir(&inst.id).unwrap();
    std::fs::create_dir_all(gd.join("mods")).unwrap();
    std::fs::write(gd.join("mods/a.jar"), vec![7u8; 5000]).unwrap();
    inst.id
}

/// L'hôte ouvre à `guest` l'accès à sa partie en cours (comme une invitation ou une demande acceptée) : sans cela, un
/// ami n'obtient ni manifeste, ni fichiers, ni tunnel. Vidé par `host_stop_sharing`.
pub fn allow(host: &Node, guest: &Node) {
    let key: [u8; 32] = hex::decode(guest.key()).unwrap().try_into().unwrap();
    host.st.access.allow_friend(&key, cubelink_app::guest_pass::PassOrigin::Invite);
}

/// Dossier de découverte partagé par les nœuds d'un même binaire de test (le code ami ne porte que la clé).
pub fn test_lookup_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("cubelink-test-lookup-tests")
}

/// Faux monde LAN : écho TCP sur un port local libre.
pub async fn echo_server() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 64];
                while let Ok(n) = s.read(&mut b).await {
                    if n == 0 || s.write_all(&b[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

/// Vrai si `guest` atteint le monde de l'hôte par le tunnel (le faux monde répond à son écho).
pub async fn tunnel_works(guest: &Node, host_key: &str) -> bool {
    let Ok(t) = guest.be.join_tunnel(host_key).await else { return false };
    let ok = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", t.local_port)).await.ok()?;
        s.write_all(b"salut").await.ok()?;
        let mut buf = [0u8; 5];
        tokio::time::timeout(Duration::from_secs(3), s.read_exact(&mut buf)).await.ok()?.ok()?;
        (&buf == b"salut").then_some(())
    }
    .await
    .is_some();
    t.stop().await;
    ok
}
