//! Événements d'un lancement : état du contrat, détection d'un plantage d'agent, garde de fin de partie.

use std::sync::Arc;

use core_lib::launch_run::{LaunchEvent, LaunchPhase, LaunchStateEvent};

use crate::error::sanitize;
use crate::state::{lock, AppState};

/// Traduit un événement de lancement en état du contrat.
pub fn state_for(id: &str, ev: &LaunchEvent) -> Option<LaunchStateEvent> {
    let mk = |state, message: Option<String>| Some(LaunchStateEvent { id: id.to_string(), state, message });
    match ev {
        LaunchEvent::Started { .. } => mk(LaunchPhase::Running, None),
        LaunchEvent::Output(_) => None,
        LaunchEvent::Exited { .. } => mk(LaunchPhase::Exited, None),
        LaunchEvent::Failed { message } => mk(LaunchPhase::Failed, Some(sanitize(message))),
    }
}

/// Une JVM qui s'arrête en moins de ce délai avec un message d'agent est attribuée à l'agent.
pub(super) const AGENT_CRASH_WINDOW: std::time::Duration = std::time::Duration::from_secs(15);

/// Ligne de sortie typique d'un échec de chargement de `-javaagent` (erreur native de la JVM).
pub(crate) fn agent_crash_marker(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains("processing of -javaagent failed")
        || l.contains("agent library failed agent_onload")
        || l.contains("error opening zip file or jar manifest missing")
        || (l.contains("unable to add") && l.contains("system class path"))
        || (l.contains("-javaagent") && (l.contains("error") || l.contains("failed")))
}

pub(super) fn is_failure(ev: &LaunchEvent) -> bool {
    matches!(ev, LaunchEvent::Failed { .. }) || matches!(ev, LaunchEvent::Exited { code } if *code != 0)
}

pub(super) struct GameGuard(pub(super) Arc<AppState>);

impl Drop for GameGuard {
    fn drop(&mut self) {
        // Filet : quoi qu'il arrive a la tache de jeu (y compris une panique), le rideau de la zone integree ne reste pas ferme.
        // Sans effet si la fin du jeu a deja ete annoncee.
        self.0.stage.run_finished();
        *lock(&self.0.game_handle) = None;
        *lock(&self.0.launch_cancel) = None;
        *lock(&self.0.game) = None;
    }
}
