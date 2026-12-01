//! Surveillance du jeu : arrêt propre, arrêt forcé et nettoyage des restes.

use super::exit::{crash_message, exit_signal};
use super::output::Sink;
use super::process::Game;
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) async fn supervise(
    mut child: Game,
    pid: u32,
    mut lines: mpsc::Receiver<String>,
    mut kill_rx: mpsc::Receiver<bool>,
    mut sink: Sink,
    ev_tx: mpsc::Sender<LaunchEvent>,
    opts: RunOptions,
    cwd: PathBuf,
    started_at: SystemTime,
) {
    sink.tx = Some(ev_tx.clone());
    let started = Instant::now();
    let mut killed = false;
    let mut lines_open = true;
    let status: std::io::Result<ExitStatus> = loop {
        tokio::select! {
            line = lines.recv(), if lines_open => match line {
                Some(l) => sink.push(&l).await,
                None => lines_open = false,
            },
            req = kill_rx.recv() => {
                // `Some(true)` : kill() explicite (arrêt propre) ; `Some(false)` : kill_now() ; `None` : RunningGame abandonné.
                killed = true;
                break terminate(&mut child, pid, req.unwrap_or(false), opts.kill_grace).await;
            }
            st = child.proc.wait() => break st,
        }
    };
    // Vide ce qui reste dans les tuyaux (sans attendre indéfiniment un petit-enfant).
    while let Ok(Some(l)) = tokio::time::timeout(Duration::from_millis(500), lines.recv()).await {
        sink.push(&l).await;
    }
    let last = sink.last_line.clone();
    sink.tx = None;

    let event = match status {
        Err(e) => LaunchEvent::Failed { message: format!("Impossible de suivre le processus Java : {e}") },
        Ok(st) => {
            let code = st.code().unwrap_or(-1);
            let signal = exit_signal(&st);
            if code == 0 || killed {
                LaunchEvent::Exited { code }
            } else {
                let early = started.elapsed() < opts.startup_grace;
                LaunchEvent::Failed { message: crash_message(code, signal, early, &cwd, started_at, pid, last).await }
            }
        }
    };
    let _ = ev_tx.send(event).await;
}

pub(super) async fn terminate(
    game: &mut Game,
    pid: u32,
    graceful: bool,
    grace: Duration,
) -> std::io::Result<ExitStatus> {
    if graceful {
        request_stop(pid).await;
        if let Ok(st) = tokio::time::timeout(grace, game.proc.wait()).await {
            // Le jeu s'est arrêté : ses descendants restants (qui ignoraient la demande) ne lui survivent pas.
            kill_leftovers(game, pid).await;
            return st;
        }
    }
    force_kill_tree(game, pid).await;
    game.proc.start_kill();
    game.proc.wait().await
}

/// Demande d'arrêt propre : `taskkill /T` (Windows), `SIGTERM` au groupe du jeu (Linux, voir `launch`).
pub(super) async fn request_stop(pid: u32) {
    #[cfg(windows)]
    {
        let mut c = Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T"]).creation_flags(0x0800_0000);
        let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
    }
    #[cfg(not(windows))]
    signal_group("-TERM", pid).await;
}

/// Après la fin du processus principal : tue ce qui reste de son groupe (Linux) ou de son Job Object (Windows). Pas de
/// `taskkill /T` ici : le PID, libéré, pourrait déjà désigner un autre processus.
pub(super) async fn kill_leftovers(game: &Game, pid: u32) {
    #[cfg(windows)]
    {
        let _ = pid;
        if let Some(job) = &game.job {
            job.terminate();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = game;
        // Le groupe garde son identifiant tant qu'il a un membre. Vide, son numéro ne peut désigner un autre groupe que si le PID
        // a été recyclé en chef de groupe dans les quelques millisecondes écoulées : risque négligeable, accepté.
        signal_group("-KILL", pid).await;
    }
}

/// Unix : envoie `sig` au groupe de processus du jeu (PGID = PID, voir `launch`). Jamais au groupe 0, qui serait celui du
/// launcher.
#[cfg(not(windows))]
pub(super) async fn signal_group(sig: &str, pid: u32) {
    if pid == 0 {
        return;
    }
    let _ = Command::new("kill")
        .args([sig, "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

/// Tue le jeu et tous ses descendants (aucun orphelin) : `taskkill /T /F` puis le Job Object (Windows), `SIGKILL` au
/// groupe du jeu (Linux).
pub(super) async fn force_kill_tree(game: &Game, pid: u32) {
    #[cfg(windows)]
    {
        let mut c = Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000);
        let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
        if let Some(job) = &game.job {
            job.terminate();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = game;
        signal_group("-KILL", pid).await;
    }
}
