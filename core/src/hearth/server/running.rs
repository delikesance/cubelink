//! Serveur en marche : configuration, état partagé et lecture de la sortie.

use super::install_types::LineSink;
use super::*;

/// Nombre de lignes de sortie gardées en mémoire.
pub(super) const KEEP_LINES: usize = 2000;
/// Longueur maximale d'une ligne gardée (octets).
pub(super) const MAX_LINE: usize = 4096;
pub(super) const SAVE_OFF_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const SAVE_FLUSH_TIMEOUT: Duration = Duration::from_secs(180);
pub(super) const SAVE_ON_TIMEOUT: Duration = Duration::from_secs(30);

/// Réglages du lancement.
#[derive(Clone)]
pub struct ServerConfig {
    pub dir: PathBuf,
    /// Exécutable Java (voir [`resolve_java`]).
    pub java: PathBuf,
    pub ram_mb: u32,
    /// Port d'écoute local ; 0 : un port libre est choisi.
    pub port: u16,
    /// L'utilisateur a accepté l'EULA de Minecraft : `eula.txt` est alors écrit. Sinon il doit déjà exister.
    pub accept_eula: bool,
    pub extra_jvm_args: Vec<String>,
    /// Délai maximal avant `Done (`.
    pub ready_timeout: Duration,
    /// Reçoit chaque ligne de la sortie du serveur (journal).
    pub on_line: Option<LineSink>,
}

impl ServerConfig {
    pub fn new(dir: impl Into<PathBuf>, java: impl Into<PathBuf>, ram_mb: u32) -> Self {
        Self {
            dir: dir.into(),
            java: java.into(),
            ram_mb,
            port: 0,
            accept_eula: false,
            extra_jvm_args: Vec::new(),
            ready_timeout: Duration::from_secs(300),
            on_line: None,
        }
    }
}

/// Comment le serveur s'est arrêté.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopOutcome {
    /// Il a fallu le tuer : `stop` n'a pas suffi dans le délai.
    pub forced: bool,
    pub exit_code: Option<i32>,
}

pub(super) struct Lines {
    pub(super) next_seq: u64,
    pub(super) buf: VecDeque<(u64, String)>,
}

pub(super) struct Shared {
    pub(super) lines: Mutex<Lines>,
    pub(super) seq_tx: watch::Sender<u64>,
    pub(super) exit_tx: watch::Sender<Option<i32>>,
    pub(super) sink: Option<LineSink>,
}

impl Shared {
    fn push(&self, line: String) {
        if let Some(s) = &self.sink {
            s(&line);
        }
        let mut g = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        let seq = g.next_seq;
        g.next_seq += 1;
        if g.buf.len() >= KEEP_LINES {
            g.buf.pop_front();
        }
        g.buf.push_back((seq, line));
        let next = g.next_seq;
        drop(g);
        self.seq_tx.send_replace(next);
    }

    pub(super) fn next_seq(&self) -> u64 {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).next_seq
    }

    pub(super) fn find_from(&self, from: u64, pred: &dyn Fn(&str) -> bool) -> (Option<String>, u64) {
        let g = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        let hit = g.buf.iter().filter(|(s, _)| *s >= from).find(|(_, l)| pred(l)).map(|(_, l)| l.clone());
        (hit, g.next_seq)
    }

    pub(super) fn tail(&self, n: usize) -> Vec<String> {
        let g = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        let skip = g.buf.len().saturating_sub(n);
        g.buf.iter().skip(skip).map(|(_, l)| l.clone()).collect()
    }
}

/// Serveur dédié en marche. L'abandonner (`drop`) le tue ; pour le fermer proprement : [`DedicatedServer::stop`].
pub struct DedicatedServer {
    pub(super) pid: u32,
    pub(super) port: u16,
    pub(super) dir: PathBuf,
    pub(super) shared: Arc<Shared>,
    pub(super) stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    pub(super) kill_tx: mpsc::Sender<()>,
}

#[derive(Debug)]
pub(super) enum WaitError {
    Exited(i32),
    Timeout,
}

/// Lit un tube ligne à ligne (UTF-8 avec remplacement, lignes tronquées à `MAX_LINE`).
pub(super) async fn read_lines<R: tokio::io::AsyncRead + Unpin>(r: R, shared: Arc<Shared>) {
    let mut reader = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        // Une ligne sans fin est coupée à 1 Mio de lecture : la mémoire reste bornée.
        let n = match (&mut reader).take(1 << 20).read_until(b'\n', &mut buf).await {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        buf.truncate(MAX_LINE);
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim_end_matches(['\r', '\n']);
        if !text.is_empty() {
            shared.push(text.to_string());
        }
    }
}
