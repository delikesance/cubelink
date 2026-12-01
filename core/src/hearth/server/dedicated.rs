//! `DedicatedServer` : lancement, pilotage par l'entrée standard et arrêt.

use super::config::{eula_accepted, eula_text, free_port, render_server_properties, server_jvm_args};
use super::install_types::InstalledServer;
use super::output::{diagnose_failure, is_ready_line, is_save_off_line, is_save_on_line, is_saved_line};
use super::running::{
    read_lines, DedicatedServer, Lines, ServerConfig, Shared, StopOutcome, WaitError, KEEP_LINES, SAVE_FLUSH_TIMEOUT,
    SAVE_OFF_TIMEOUT, SAVE_ON_TIMEOUT,
};
use super::*;

impl DedicatedServer {
    /// Écrit la configuration, lance le serveur et attend qu'il soit prêt (`Done (`).
    ///
    /// Si le serveur s'arrête avant, ou dépasse `ready_timeout`, l'erreur porte les dernières lignes de sa sortie et,
    /// si on le devine, le mod en cause.
    pub async fn start(cfg: &ServerConfig, installed: &InstalledServer) -> Result<DedicatedServer> {
        let server = Self::spawn(cfg, installed).await?;
        if let Err(e) = server.wait_ready(cfg.ready_timeout).await {
            server.kill().await;
            return Err(e);
        }
        // Un mod qui écoute hors de la boucle locale est noté, jamais bloqué : le groupe choisit ses mods librement.
        if let Some(note) = server.exposure_note().await {
            tracing::warn!("{note}");
        }
        Ok(server)
    }

    /// Contrôle des sockets du processus Java (§ 6.7) : une écoute hors boucle locale donne une note qui nomme le mod
    /// probable et le port (`None` sinon). À appeler une fois `Done (` vu ; [`DedicatedServer::start`] le fait. Ne
    /// s'applique qu'au processus lancé directement, pas à ses éventuels enfants.
    pub async fn exposure_note(&self) -> Option<String> {
        if self.pid == 0 || !self.is_running() {
            return None;
        }
        let found = crate::hearth::netguard::audit(self.pid).await;
        let first = found.first()?;
        let lines = self.shared.tail(KEEP_LINES);
        let dir = self.dir.clone();
        let port = first.port;
        let hint = tokio::task::spawn_blocking(move || crate::hearth::netguard::probable_mod(port, &dir, &lines))
            .await
            .ok()
            .flatten();
        tracing::warn!("le serveur écoute hors de la boucle locale : {found:?}");
        Some(crate::hearth::netguard::exposure_message(first, hint.as_deref()))
    }

    /// Comme [`DedicatedServer::start`], sans attendre que le serveur soit prêt.
    pub async fn spawn(cfg: &ServerConfig, installed: &InstalledServer) -> Result<DedicatedServer> {
        if !(512..=1 << 20).contains(&cfg.ram_mb) {
            return Err(Error::Invalid(format!("mémoire du serveur invalide : {} Mo", cfg.ram_mb)));
        }
        if !cfg.java.is_file() {
            return Err(Error::NotFound("Java du serveur".into()));
        }
        if installed.args.is_empty() {
            return Err(Error::Invalid("serveur non installé".into()));
        }
        let dir = cfg.dir.clone();
        tokio::fs::create_dir_all(&dir).await?;
        if cfg.accept_eula {
            tokio::fs::write(dir.join("eula.txt"), eula_text()).await?;
        } else if !eula_accepted(&dir) {
            return Err(Error::Invalid("l'EULA de Minecraft n'a pas été acceptée".into()));
        }
        let port = if cfg.port == 0 { free_port()? } else { cfg.port };
        let props_path = dir.join("server.properties");
        let existing = tokio::fs::read_to_string(&props_path).await.unwrap_or_default();
        tokio::fs::write(&props_path, render_server_properties(&existing, port)).await?;
        // Configs des mods qui ouvrent un port : liées à la boucle locale avant le démarrage (§ 6.7).
        for rel in crate::hearth::netguard::harden_configs(&dir).await? {
            tracing::info!("config du serveur liée à 127.0.0.1 : {rel}");
        }

        let mut args = server_jvm_args(cfg.ram_mb, installed.java_major);
        args.extend(cfg.extra_jvm_args.iter().cloned());
        args.extend(installed.args.iter().cloned());
        let mut cmd = Command::new(&cfg.java);
        cmd.args(&args)
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().map_err(|e| Error::Other(format!("impossible de lancer le serveur : {e}")))?;
        let pid = child.id().unwrap_or(0);
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (seq_tx, _) = watch::channel(0u64);
        let (exit_tx, _) = watch::channel(None);
        let shared = Arc::new(Shared {
            lines: Mutex::new(Lines { next_seq: 0, buf: VecDeque::new() }),
            seq_tx,
            exit_tx,
            sink: cfg.on_line.clone(),
        });
        let mut readers = Vec::new();
        if let Some(o) = stdout {
            readers.push(tokio::spawn(read_lines(o, shared.clone())));
        }
        if let Some(e) = stderr {
            readers.push(tokio::spawn(read_lines(e, shared.clone())));
        }
        let (kill_tx, mut kill_rx) = mpsc::channel::<()>(1);
        let sh = shared.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                s = child.wait() => s,
                // Demande d'arrêt forcé, ou `DedicatedServer` abandonné.
                _ = kill_rx.recv() => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            // Les dernières lignes sont lues avant d'annoncer la fin (les tubes peuvent rester ouverts : délai).
            for r in readers {
                let _ = tokio::time::timeout(Duration::from_secs(2), r).await;
            }
            sh.exit_tx.send_replace(Some(status.ok().and_then(|s| s.code()).unwrap_or(-1)));
        });
        Ok(DedicatedServer { pid, port, dir, shared, stdin: tokio::sync::Mutex::new(stdin), kill_tx })
    }

    /// PID du processus Java.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Port d'écoute local (127.0.0.1).
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Dossier du serveur.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Dossier du monde (`level-name=world`).
    pub fn world_dir(&self) -> PathBuf {
        self.dir.join("world")
    }

    pub fn is_running(&self) -> bool {
        self.shared.exit_tx.borrow().is_none()
    }

    /// Code de sortie, une fois le serveur arrêté.
    pub fn exit_code(&self) -> Option<i32> {
        *self.shared.exit_tx.borrow()
    }

    /// Les `n` dernières lignes de la sortie.
    pub fn recent_lines(&self, n: usize) -> Vec<String> {
        self.shared.tail(n)
    }

    /// Attend la fin du processus et rend son code de sortie.
    pub async fn wait_exit(&self) -> i32 {
        let mut rx = self.shared.exit_tx.subscribe();
        let code = match rx.wait_for(|c| c.is_some()).await {
            Ok(c) => c.unwrap_or(-1),
            Err(_) => -1,
        };
        code
    }

    /// Attend `Done (` dans la sortie.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        match self.wait_line(0, &is_ready_line, timeout).await {
            Ok(_) => Ok(()),
            Err(WaitError::Exited(code)) => {
                Err(Error::Other(self.failure_text(&format!("le serveur s'est arrêté au démarrage (code {code})"))))
            }
            Err(WaitError::Timeout) => Err(Error::Other(
                self.failure_text(&format!("le serveur n'est pas prêt après {} s", timeout.as_secs())),
            )),
        }
    }

    fn failure_text(&self, head: &str) -> String {
        let lines = self.shared.tail(KEEP_LINES);
        let mut s = head.to_string();
        if let Some(m) = diagnose_failure(&lines) {
            s.push_str(&format!(" ; mod probablement en cause : {m}"));
        }
        let tail: Vec<String> = lines.iter().rev().take(10).rev().cloned().collect();
        if !tail.is_empty() {
            s.push_str(&format!("\n{}", tail.join("\n")));
        }
        s
    }

    async fn wait_line(
        &self,
        from: u64,
        pred: &dyn Fn(&str) -> bool,
        timeout: Duration,
    ) -> std::result::Result<String, WaitError> {
        let mut seq_rx = self.shared.seq_tx.subscribe();
        let mut exit_rx = self.shared.exit_tx.subscribe();
        let deadline = Instant::now() + timeout;
        let mut scanned = from;
        loop {
            let (hit, next) = self.shared.find_from(scanned, pred);
            if let Some(l) = hit {
                return Ok(l);
            }
            scanned = next;
            if let Some(code) = *exit_rx.borrow() {
                // La fin est publiée après la lecture des dernières lignes : cette passe était la dernière.
                return Err(WaitError::Exited(code));
            }
            tokio::select! {
                _ = seq_rx.changed() => {}
                _ = exit_rx.changed() => {}
                _ = tokio::time::sleep_until(deadline) => return Err(WaitError::Timeout),
            }
        }
    }

    async fn send(&self, command: &str) -> Result<()> {
        let mut g = self.stdin.lock().await;
        let stdin = g.as_mut().ok_or_else(|| Error::Other("le serveur n'écoute plus ses commandes".into()))?;
        let line = format!("{command}\n");
        let res = tokio::time::timeout(Duration::from_secs(10), async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        })
        .await;
        match res {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                *g = None;
                Err(Error::Other(format!("commande « {command} » non envoyée : {e}")))
            }
            Err(_) => Err(Error::Other(format!("commande « {command} » non envoyée : délai dépassé"))),
        }
    }

    /// Envoie `command` et attend la ligne de confirmation `ok` (reconnue sur le message du journal).
    async fn command_expect(&self, command: &str, ok: &dyn Fn(&str) -> bool, timeout: Duration) -> Result<()> {
        if !self.is_running() {
            return Err(Error::Other(format!("commande « {command} » impossible : le serveur est arrêté")));
        }
        // Le repère est pris AVANT l'envoi : la confirmation ne peut pas être manquée.
        let from = self.shared.next_seq();
        self.send(command).await?;
        match self.wait_line(from, ok, timeout).await {
            Ok(_) => Ok(()),
            Err(WaitError::Exited(code)) => {
                Err(Error::Other(format!("le serveur s'est arrêté pendant « {command} » (code {code})")))
            }
            Err(WaitError::Timeout) => Err(Error::Other(format!(
                "« {command} » : pas de confirmation du serveur après {} s",
                timeout.as_secs()
            ))),
        }
    }

    /// `save-off` : coupe la sauvegarde automatique.
    pub async fn save_off(&self) -> Result<()> {
        self.command_expect("save-off", &is_save_off_line, SAVE_OFF_TIMEOUT).await
    }

    /// `save-all flush` : écrit tous les chunks sur le disque.
    pub async fn save_all_flush(&self) -> Result<()> {
        self.command_expect("save-all flush", &is_saved_line, SAVE_FLUSH_TIMEOUT).await
    }

    /// `save-on` : rétablit la sauvegarde automatique.
    pub async fn save_on(&self) -> Result<()> {
        self.command_expect("save-on", &is_save_on_line, SAVE_ON_TIMEOUT).await
    }

    /// Point de reprise : `save-off`, `save-all flush`, `copy`, `save-on`. La sauvegarde automatique est rétablie même
    /// si `copy` échoue (ou panique, la panique est alors relancée). L'erreur de `copy` prime sur celle de `save-on`.
    pub async fn checkpoint<F, Fut, T>(&self, copy: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let first = async {
            self.save_off().await?;
            self.save_all_flush().await
        }
        .await;
        let outcome = match first {
            Ok(()) => AssertUnwindSafe(async { copy().await }).catch_unwind().await,
            Err(e) => Ok(Err(e)),
        };
        // Toujours tenté, même après un échec de `save-off` (la commande a pu partir sans que la réponse arrive).
        let on = self.save_on().await;
        match outcome {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(Err(e)) => Err(e),
            Ok(Ok(v)) => on.map(|()| v),
        }
    }

    /// Annonce `text` à tous les joueurs (`tellraw @a`). Le texte passe par du JSON : aucun caractère ne peut sortir de la
    /// commande (guillemets, retours à la ligne).
    pub async fn say(&self, text: &str) -> Result<()> {
        let json = serde_json::json!({ "text": text, "color": "yellow" });
        self.send(&format!("tellraw @a {json}")).await
    }

    /// Arrêt propre : `stop`, puis, si le serveur n'est pas parti après `grace`, arrêt forcé.
    pub async fn stop(&self, grace: Duration) -> StopOutcome {
        if let Some(code) = self.exit_code() {
            return StopOutcome { forced: false, exit_code: Some(code) };
        }
        let _ = self.send("stop").await;
        match tokio::time::timeout(grace, self.wait_exit()).await {
            Ok(code) => StopOutcome { forced: false, exit_code: Some(code) },
            Err(_) => {
                self.kill().await;
                StopOutcome { forced: true, exit_code: self.exit_code() }
            }
        }
    }

    /// Arrêt forcé immédiat (le monde peut perdre les dernières minutes).
    pub async fn kill(&self) {
        let _ = self.kill_tx.send(()).await;
        let _ = tokio::time::timeout(Duration::from_secs(10), self.wait_exit()).await;
    }
}
