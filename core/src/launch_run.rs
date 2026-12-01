//! Tâche I3 : lancement et suivi du processus Java.
//!
//! * pas de shell : `tokio::process::Command` directement sur `cmd.program` ;
//! * stdout et stderr fusionnés, écrits dans `<log_dir>/latest.log` (taille bornée, rotation
//!   simple vers `latest.log.old`) ; le jeton d'accès n'apparaît jamais (remplacé par `***`) ;
//! * flux d'événements [`LaunchEvent`] (sorties limitées en débit) ;
//! * aucun processus orphelin : si le [`RunningGame`] est abandonné, le jeu est arrêté.
//!
//! Attention : `events()` retire le récepteur du `RunningGame`, qui doit rester vivant
//! tant que le jeu doit tourner (sa destruction arrête le jeu).

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use futures_util::stream::{self, Stream};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};

use crate::launch_args::LaunchCommand;
use crate::types::{Error, Result};

mod plan;
mod process;
mod env;
mod output;
mod supervise;
mod exit;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_linux_env;

pub use env::{FONTCONFIG_NO_COLRV1, FONTCONFIG_NO_COLRV1_XML, wants_no_colrv1_fonts};
use plan::{wrap, Plan};
use process::{start};

const MASK: &str = "***";
/// Places réservées dans le canal pour les événements d'état (jamais perdus).
const RESERVED_SLOTS: usize = 8;
const EVENT_CAPACITY: usize = 1024;
/// Longueur maximale d'une ligne conservée (le reste est tronqué).
const MAX_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchEvent {
    Started { pid: u32 },
    Output(String),
    Exited { code: i32 },
    Failed { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum LaunchPhase {
    Preparing,
    Running,
    Exited,
    Failed,
}

/// Forme du contrat : `{ id, state, message? }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LaunchStateEvent {
    pub id: String,
    pub state: LaunchPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Un code de sortie non nul dans ce délai est signalé comme un échec au démarrage.
    pub startup_grace: Duration,
    /// Délai entre la demande de terminaison et l'arrêt forcé.
    pub kill_grace: Duration,
    /// Taille maximale de `latest.log` avant rotation.
    pub max_log_bytes: u64,
    /// Nombre maximal d'événements `Output` par seconde (le journal reçoit tout).
    pub output_lines_per_sec: u32,
    /// Linux : le jeu est dans la Scène (fenêtre adoptée via X11) ; il doit créer sa fenêtre en X11/XWayland et non en
    /// Wayland natif (inadoptable). Sans effet hors Linux.
    pub force_x11: bool,
    /// Commande d'enrobage placée devant Java (Linux : `gamemoderun`, `mangohud`...), déjà découpée. Vide : Java direct.
    /// Ignorée sous Windows (elle empêcherait de cacher la première fenêtre du jeu).
    pub wrapper: Vec<String>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            startup_grace: Duration::from_secs(10),
            kill_grace: Duration::from_secs(5),
            max_log_bytes: 2 * 1024 * 1024,
            output_lines_per_sec: 200,
            force_x11: false,
            wrapper: Vec::new(),
        }
    }
}

pub struct RunningGame {
    pub pid: u32,
    events: Option<mpsc::Receiver<LaunchEvent>>,
    /// `true` : arrêt propre d'abord ; `false` : arrêt forcé tout de suite.
    kill_tx: mpsc::Sender<bool>,
    done: watch::Receiver<bool>,
}

impl RunningGame {
    /// Récupère le flux d'événements (une seule fois).
    pub fn events(&mut self) -> Option<mpsc::Receiver<LaunchEvent>> {
        self.events.take()
    }

    /// Termine proprement le jeu, puis le tue après `kill_grace`. Rend la main à la fin du processus.
    pub async fn kill(&self) -> Result<()> {
        let _ = self.kill_tx.send(true).await;
        self.wait().await;
        Ok(())
    }

    /// Tue le jeu (et ses processus enfants) tout de suite, sans demande d'arrêt propre ni délai : pour un jeu qui
    /// n'a encore rien à enregistrer (en cours de chargement). Rend la main à la fin du processus.
    pub async fn kill_now(&self) {
        let _ = self.kill_tx.send(false).await;
        self.wait().await;
    }

    /// Attend la fin du processus.
    pub async fn wait(&self) {
        let mut done = self.done.clone();
        let _ = done.wait_for(|d| *d).await;
    }
}

/// Lance le jeu avec les options par défaut.
pub async fn spawn(cmd: &LaunchCommand, log_dir: &Path) -> Result<RunningGame> {
    spawn_with(cmd, log_dir, RunOptions::default()).await
}

pub async fn spawn_with(cmd: &LaunchCommand, log_dir: &Path, opts: RunOptions) -> Result<RunningGame> {
    // Les valeurs masquées par `redacted_args` sont les secrets à filtrer.
    let redacted = cmd.redacted_args();
    let secrets = cmd
        .args
        .iter()
        .zip(redacted.iter())
        .filter(|(a, r)| a != r)
        .map(|(a, _)| a.clone())
        .collect();
    let (program, args, shown_args, wrapped) = wrap(&opts.wrapper, &cmd.program, &cmd.args, redacted);
    start(Plan {
        program,
        args,
        shown_args,
        wrapped,
        cwd: cmd.cwd.clone(),
        hide_first_window: cmd.hide_first_window,
        force_x11: opts.force_x11,
        secrets,
        log_dir: log_dir.to_path_buf(),
        opts,
    })
    .await
}

/// Traduit les événements en états du contrat. Le flux se termine après `exited` / `failed`.
/// Abandonner le flux abandonne le `RunningGame` et donc arrête le jeu.
pub fn launch_state_stream(id: impl Into<String>, mut game: RunningGame) -> Pin<Box<dyn Stream<Item = LaunchStateEvent> + Send>> {
    let rx = game.events();
    let state = (id.into(), game, rx, false);
    Box::pin(stream::unfold(state, |(id, game, mut rx, mut sent_prep)| async move {
        let ev = |state, message| LaunchStateEvent { id: id.clone(), state, message };
        if !sent_prep {
            sent_prep = true;
            let e = ev(LaunchPhase::Preparing, None);
            return Some((e, (id, game, rx, sent_prep)));
        }
        let rx_ref = rx.as_mut()?;
        loop {
            let out = match rx_ref.recv().await {
                Some(LaunchEvent::Started { .. }) => ev(LaunchPhase::Running, None),
                Some(LaunchEvent::Output(_)) => continue,
                Some(LaunchEvent::Exited { code }) => {
                    let m = (code != 0).then(|| format!("Code de sortie {code}"));
                    // Terminal : plus de récepteur, le flux s'arrête au prochain appel.
                    rx = None;
                    return Some((ev(LaunchPhase::Exited, m), (id, game, rx, sent_prep)));
                }
                Some(LaunchEvent::Failed { message }) => {
                    rx = None;
                    return Some((ev(LaunchPhase::Failed, Some(message)), (id, game, rx, sent_prep)));
                }
                None => return None,
            };
            return Some((out, (id, game, rx, sent_prep)));
        }
    }))
}

/// Pure : première ligne du journal de lancement, relisible par `instance::split_args_shell(_, false)` (voir `command_line`).
fn header_line(program: &Path, args: &[String]) -> String {
    format!("# {}", crate::command_line::command_line(&program.display().to_string(), args))
}
