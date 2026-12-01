//! Faux serveur, faux lanceur et pairs de test partagés par les scénarios Hearth.

use crate::common::{befriend, wait_for, world, Node};
use core_lib::types::HearthStateKind;
use cubelink_app::hearth::{BoxFut, ClientLauncher, RunningServer, ServerRunner, ServerSpec, Timings};
use cubelink_app::state::{lock, AppState};
use p2p_lib::hearth::model::GroupId;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Serveur factice : un monde de fichiers dans `dir/world`, un écho TCP en guise de monde, et un fichier de plus à chaque
/// arrêt (le monde « joué » diffère d'une partie à l'autre).
pub(crate) struct FakeServer {
    pub(crate) port: u16,
    pub(crate) dir: PathBuf,
    pub(crate) task: tokio::task::JoinHandle<()>,
    pub(crate) calls: Arc<Mutex<Vec<&'static str>>>,
    /// `save-on` n'est jamais confirmé (serveur chargé) : `flush_end` reste en attente après avoir noté l'appel.
    pub(crate) hang_end: Arc<std::sync::atomic::AtomicBool>,
    /// Code de sortie : `wait_exit` rend dès qu'il est posé (le test fait « mourir » le serveur sans passer par `stop`).
    pub(crate) exit: tokio::sync::watch::Receiver<Option<i32>>,
    /// Sortie du serveur, telle que la lit `recent_lines`.
    pub(crate) log: Arc<Mutex<Vec<String>>>,
}

impl RunningServer for FakeServer {
    fn port(&self) -> u16 {
        self.port
    }
    fn world_dir(&self) -> PathBuf {
        self.dir.join("world")
    }
    fn flush_begin(&self) -> BoxFut<'_, Result<(), String>> {
        self.calls.lock().unwrap().push("save-off");
        Box::pin(async { Ok(()) })
    }
    fn flush_end(&self) -> BoxFut<'_, Result<(), String>> {
        self.calls.lock().unwrap().push("save-on");
        if self.hang_end.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        Box::pin(async { Ok(()) })
    }
    fn stop(&self, _grace: Duration) -> BoxFut<'_, ()> {
        self.calls.lock().unwrap().push("stop");
        let n = std::fs::read_dir(self.world_dir()).map(|d| d.count()).unwrap_or(0);
        std::fs::write(self.world_dir().join(format!("partie-{n}.txt")), format!("jouée {n}")).unwrap();
        self.task.abort();
        Box::pin(async {})
    }
    fn wait_exit(&self) -> BoxFut<'_, i32> {
        let mut rx = self.exit.clone();
        Box::pin(async move {
            let code = rx.wait_for(Option::is_some).await.ok().and_then(|c| *c);
            match code {
                Some(c) => c,
                // L'émetteur est gardé par le lanceur : sans code posé, le serveur tourne.
                None => std::future::pending().await,
            }
        })
    }
    fn recent_lines(&self, n: usize) -> Vec<String> {
        let l = self.log.lock().unwrap();
        l[l.len().saturating_sub(n)..].to_vec()
    }
    fn say(&self, _text: &str) -> BoxFut<'_, ()> {
        self.calls.lock().unwrap().push("say");
        Box::pin(async {})
    }
}

#[derive(Default)]
pub(crate) struct FakeRunner {
    pub(crate) calls: Arc<Mutex<Vec<&'static str>>>,
    pub(crate) specs: Arc<Mutex<Vec<ServerSpec>>>,
    pub(crate) hang_end: Arc<std::sync::atomic::AtomicBool>,
    /// Lignes de log que le prochain serveur « a écrites ».
    pub(crate) log: Arc<Mutex<Vec<String>>>,
    /// Pour faire mourir le serveur en cours avec un code de sortie.
    pub(crate) exit_tx: Arc<Mutex<Option<tokio::sync::watch::Sender<Option<i32>>>>>,
}

impl FakeRunner {
    /// Le serveur en cours meurt seul avec ce code de sortie (sans `stop` demandé).
    pub(crate) fn die(&self, code: i32) {
        self.exit_tx.lock().unwrap().as_ref().expect("aucun serveur lancé").send(Some(code)).unwrap();
    }
}

impl ServerRunner for FakeRunner {
    fn start(&self, spec: ServerSpec) -> BoxFut<'static, Result<Arc<dyn RunningServer>, String>> {
        let (calls, specs, hang_end) = (self.calls.clone(), self.specs.clone(), self.hang_end.clone());
        let (log, exit_slot) = (self.log.clone(), self.exit_tx.clone());
        Box::pin(async move {
            let world = spec.dir.join("world");
            std::fs::create_dir_all(&world).unwrap();
            if !world.join("level.dat").exists() {
                std::fs::write(world.join("level.dat"), b"nouveau monde").unwrap();
            }
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let task = tokio::spawn(async move {
                loop {
                    let Ok((mut s, _)) = l.accept().await else { break };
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
            calls.lock().unwrap().push("start");
            let dir = spec.dir.clone();
            specs.lock().unwrap().push(spec);
            let (tx, exit) = tokio::sync::watch::channel(None);
            *exit_slot.lock().unwrap() = Some(tx);
            Ok(Arc::new(FakeServer { port, dir, task, calls, hang_end, exit, log }) as Arc<dyn RunningServer>)
        })
    }
}

/// Lanceur factice : note où le jeu se connecte et tient le verrou de jeu comme le ferait un vrai jeu ouvert.
#[derive(Default)]
pub(crate) struct FakeLauncher {
    pub(crate) launched: Arc<Mutex<Vec<(String, u16)>>>,
}

impl ClientLauncher for FakeLauncher {
    fn launch(&self, st: &Arc<AppState>, instance: &str, port: u16) -> BoxFut<'static, Result<(), String>> {
        self.launched.lock().unwrap().push((instance.to_string(), port));
        *lock(&st.game) = Some(instance.to_string());
        Box::pin(async { Ok(()) })
    }
}

/// Emplacement du nœud : vidable, pour libérer les verrous du disque avant un redémarrage.
pub(crate) struct Slot(pub(crate) Option<Node>);

impl std::ops::Deref for Slot {
    type Target = Node;
    fn deref(&self) -> &Node {
        self.0.as_ref().expect("nœud arrêté")
    }
}

pub(crate) struct Peer {
    pub(crate) node: Slot,
    pub(crate) dir: tempfile::TempDir,
    pub(crate) name: &'static str,
    pub(crate) instance: String,
    pub(crate) runner: Arc<FakeRunner>,
    pub(crate) launcher: Arc<FakeLauncher>,
    pub(crate) stopped: std::sync::atomic::AtomicBool,
}

impl Peer {
    pub(crate) async fn start(name: &'static str) -> Peer {
        let dir = tempfile::tempdir().unwrap();
        let node = Node::start(dir.path(), name).await;
        let instance = world(&node);
        let mut p = Peer {
            node: Slot(Some(node)),
            dir,
            name,
            instance,
            runner: Arc::default(),
            launcher: Arc::default(),
            stopped: Default::default(),
        };
        p.wire();
        p
    }

    pub(crate) fn wire(&mut self) {
        self.runner = Arc::default();
        self.launcher = Arc::default();
        // Hearth est coupé par défaut (docs/hearth.md § 12.1 n° 63) : les scénarios l'activent.
        self.node.st.hearth.set_enabled(true);
        self.node.st.hearth.set_runner(self.runner.clone());
        self.node.st.hearth.set_launcher(self.launcher.clone());
        self.node.st.hearth.set_timings(Timings {
            round_hello: TEST_PEER_WAIT,
            claim: TEST_PEER_WAIT,
            broadcast: TEST_PEER_WAIT,
            ..Timings::default()
        });
    }

    /// Arrêt puis redémarrage avec le même dossier (même identité, mêmes groupes).
    pub(crate) async fn restart(&mut self) {
        self.stop().await;
        // L'ancien nœud doit disparaître avant le nouveau : le magasin de blobs garde un verrou tant qu'il existe.
        drop(self.node.0.take());
        self.node = Slot(Some(Node::start(self.dir.path(), self.name).await));
        self.stopped.store(false, std::sync::atomic::Ordering::SeqCst);
        self.wire();
    }

    pub(crate) async fn stop(&self) {
        // Un second arrêt du même nœud ne doit pas rouvrir la porte à des tâches de fond : on ne l'arrête qu'une fois.
        if !self.stopped.swap(true, std::sync::atomic::Ordering::SeqCst) {
            self.node.be.shutdown().await;
        }
    }

    pub(crate) fn key(&self) -> [u8; 32] {
        hex::decode(self.node.key()).unwrap().try_into().unwrap()
    }

    pub(crate) fn rt(&self) -> &Arc<cubelink_app::hearth::HearthRuntime> {
        &self.node.st.hearth
    }

    pub(crate) fn state_of(&self, g: &GroupId) -> HearthStateKind {
        self.rt().card(g).unwrap().state
    }

    /// La partie du jeu se termine (le joueur ferme Minecraft).
    pub(crate) fn close_game(&self) {
        *lock(&self.node.st.game) = None;
    }
}

pub(crate) fn save_world(peer: &Peer, name: &str) {
    let gd = peer.node.st.instances.game_dir(&peer.instance).unwrap();
    let w = gd.join("saves").join(name);
    std::fs::create_dir_all(w.join("region")).unwrap();
    std::fs::create_dir_all(w.join("playerdata")).unwrap();
    std::fs::write(w.join("level.dat"), b"level du monde d'Alice").unwrap();
    std::fs::write(w.join("region/r.0.0.mca"), (0..300_000u32).map(|i| (i % 251) as u8).collect::<Vec<u8>>()).unwrap();
    std::fs::write(w.join("playerdata/joueur.dat"), b"inventaire").unwrap();
    std::fs::write(w.join("session.lock"), b"verrou").unwrap();
}

pub(crate) fn read_tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push((
                    e.path().strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"),
                    std::fs::read(e.path()).unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

pub(crate) async fn echo_works(port: u16) -> bool {
    let ok = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        s.write_all(b"salut").await.ok()?;
        let mut buf = [0u8; 5];
        tokio::time::timeout(Duration::from_secs(3), s.read_exact(&mut buf)).await.ok()?.ok()?;
        (&buf == b"salut").then_some(())
    }
    .await;
    ok.is_some()
}

/// Attente d'un membre hors ligne (sonde, claim, diffusion) : 4 à 8 s en production, raccourcie ici (chaque scénario en
/// enchaîne des dizaines). Assez large pour qu'un membre en ligne réponde même quand d'autres binaires de test chargent la
/// machine.
pub(crate) const TEST_PEER_WAIT: Duration = Duration::from_secs(2);

/// Crée un groupe (Alice crée, les autres acceptent l'invitation et relient leur instance), sans monde de départ.
pub(crate) async fn group_of(names: &[&'static str]) -> (Vec<Peer>, GroupId, String) {
    let mut peers = Vec::new();
    for n in names {
        peers.push(Peer::start(n).await);
    }
    for i in 0..peers.len() {
        for j in (i + 1)..peers.len() {
            befriend(&peers[i].node, &peers[j].node).await;
        }
    }
    for p in &peers {
        let others: Vec<&Peer> = peers.iter().filter(|o| o.key() != p.key()).collect();
        wait_for("amis de tout le monde", 20, || {
            others.iter().all(|o| p.node.st.friends.is_friend(&o.node.key()).unwrap())
        })
        .await;
    }
    let others: Vec<String> = peers[1..].iter().map(|p| p.node.key()).collect();
    let card = peers[0].node.st.hearth_create("Les copains", &peers[0].instance, None, others).await.unwrap();
    let g = GroupId::from_hex(&card.id).unwrap();
    for p in &peers[1..] {
        wait_for("invitation de groupe", 30, || p.node.st.hearth_invites().len() == 1).await;
        let inv = p.node.st.hearth_invites().remove(0);
        p.node.st.hearth_invite_accept(&inv.group_id).unwrap();
        p.node.st.hearth_set_instance(&inv.group_id, &p.instance).await.unwrap();
    }
    for p in &peers {
        p.node.st.hearth_eula_accept();
        p.rt().probe_all().await;
    }
    (peers, g, card.id)
}

/// Écrit un petit monde dans `dir` (chaque `txt` donne un monde distinct).
pub(crate) fn small_world(dir: &Path, txt: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("level.dat"), txt).unwrap();
}
