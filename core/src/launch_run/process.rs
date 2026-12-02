//! Processus Java : groupe, lancement et démarrage.

#[cfg(target_os = "linux")]
use super::env::{clean_linux_env, x11_forced_env};
use super::output::{read_lines, Sink};
use super::plan::Plan;
use super::supervise::supervise;
use super::*;

/// Le processus du jeu, quel que soit le chemin qui l'a créé : `tokio` (cas normal) ou `hidden_spawn` (Windows,
/// première fenêtre cachée). Le suivi (`supervise`) ne connaît que ceci.
// Une seule valeur par jeu lancé : la différence de taille ne coûte rien, et le cas normal reste sans indirection.
#[allow(clippy::large_enum_variant)]
pub(super) enum Proc {
    Tokio(Child),
    #[cfg(windows)]
    Hidden(crate::hidden_spawn::Process),
}

/// Le processus du jeu et ce qui permet d'arrêter tous ses descendants : son groupe de processus sous Linux (créé au
/// lancement, d'identifiant le PID), un Job Object sous Windows.
pub(super) struct Game {
    pub(super) proc: Proc,
    #[cfg(windows)]
    pub(super) job: Option<crate::win_job::Job>,
}

impl Game {
    #[cfg(not(windows))]
    fn new(proc: Proc) -> Self {
        Self { proc }
    }

    /// Windows : place le processus dans un Job Object (sans `KILL_ON_JOB_CLOSE` : un jeu dans sa propre fenêtre
    /// survit à la fermeture du launcher). Échec (processus déjà fini...) : arrêt par `taskkill /T` seulement.
    #[cfg(windows)]
    fn new(proc: Proc) -> Self {
        let handle = match &proc {
            Proc::Tokio(c) => c.raw_handle().map(|h| h as windows_sys::Win32::Foundation::HANDLE),
            Proc::Hidden(p) => Some(p.raw_handle()),
        };
        // SAFETY : le handle vient du processus `proc`, vivant et possédé ici pendant l'appel.
        let job = handle.and_then(|h| unsafe { crate::win_job::Job::for_process(h) });
        Self { proc, job }
    }
}

impl Proc {
    pub(super) async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        match self {
            Proc::Tokio(c) => c.wait().await,
            #[cfg(windows)]
            Proc::Hidden(p) => p.wait().await,
        }
    }

    pub(super) fn start_kill(&mut self) {
        match self {
            Proc::Tokio(c) => {
                let _ = c.start_kill();
            }
            #[cfg(windows)]
            Proc::Hidden(p) => p.kill(),
        }
    }
}

/// Crée le processus et branche ses sorties sur `lines`. Rend le processus et son PID.
pub(super) fn launch(plan: &Plan, lines: &mpsc::Sender<String>) -> std::io::Result<(Game, u32)> {
    #[cfg(windows)]
    if plan.hide_first_window {
        let (process, out) = crate::hidden_spawn::spawn(&plan.program, &plan.args, &plan.cwd)?;
        let pid = process.pid();
        tokio::spawn(read_lines(tokio::fs::File::from_std(out), lines.clone()));
        return Ok((Game::new(Proc::Hidden(process)), pid));
    }
    let mut command = Command::new(&plan.program);
    command
        .args(&plan.args)
        .current_dir(&plan.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                                         // Linux : groupe de processus propre au jeu (PGID = PID), pour arrêter aussi ses descendants (`killpg`).
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(target_os = "linux")]
    {
        clean_linux_env(&mut command);
        if plan.force_x11 {
            command.envs(x11_forced_env());
        }
    }
    let mut child = command.spawn()?;
    let pid = child.id().unwrap_or(0);
    if let Some(out) = child.stdout.take() {
        tokio::spawn(read_lines(out, lines.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(read_lines(err, lines.clone()));
    }
    Ok((Game::new(Proc::Tokio(child)), pid))
}

pub(super) async fn start(plan: Plan) -> Result<RunningGame> {
    if !plan.cwd.is_dir() {
        return Err(Error::NotFound(format!("dossier de l'instance introuvable : {}", plan.cwd.display())));
    }
    tokio::fs::create_dir_all(&plan.log_dir).await?;
    let log_path = plan.log_dir.join("latest.log");
    let mut sink = Sink::open(log_path, &plan).await?;

    let started_at = SystemTime::now();
    let (line_tx, line_rx) = mpsc::channel::<String>(256);
    let (child, pid) = launch(&plan, &line_tx).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound && plan.wrapped {
            Error::NotFound(format!(
                "commande d'enrobage introuvable : {} (vérifiez le réglage de l'instance)",
                plan.program.display()
            ))
        } else if e.kind() == std::io::ErrorKind::NotFound {
            Error::NotFound(format!(
                "Java introuvable : {} (installez Java ou vérifiez le chemin dans les réglages)",
                plan.program.display()
            ))
        } else {
            Error::Io(e)
        }
    })?;
    drop(line_tx);

    let (ev_tx, ev_rx) = mpsc::channel(EVENT_CAPACITY);
    let (kill_tx, kill_rx) = mpsc::channel(1);
    let (done_tx, done_rx) = watch::channel(false);
    let _ = ev_tx.try_send(LaunchEvent::Started { pid });
    sink.header(&plan.program, &plan.shown_args).await;

    let cwd = plan.cwd.clone();
    let opts = plan.opts.clone();
    tokio::spawn(async move {
        supervise(child, pid, line_rx, kill_rx, sink, ev_tx, opts, cwd, started_at).await;
        let _ = done_tx.send(true);
    });

    Ok(RunningGame { pid, events: Some(ev_rx), kill_tx, done: done_rx })
}
