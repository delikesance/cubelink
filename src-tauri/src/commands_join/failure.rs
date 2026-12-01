//! Échecs d'un transfert : étape, message affiché, détails techniques, progression d'échec.

use core_lib::types::{Error, TransferPhase, TransferProgress};

use crate::error::user_msg;
use crate::state::AppState;

pub(super) fn progress(phase: TransferPhase) -> TransferProgress {
    TransferProgress { phase, files_done: 0, files_total: 0, bytes_done: 0, bytes_total: 0, speed_bps: 0, error: None }
}

/// Étape où une erreur survient (change le sens d'une erreur réseau).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Receive,
    Install,
}

pub(super) fn disk_full(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::StorageFull
        || matches!(e.raw_os_error(), Some(112) | Some(28) | Some(39) | Some(122))
}

/// Message d'échec reconnaissable par l'interface (phase `failed`).
pub fn failure_message(e: &Error, stage: Stage) -> String {
    match e {
        Error::Io(io) if disk_full(io) => "disque plein : libérez de l'espace puis reprenez".into(),
        Error::Integrity { .. } => "fichier corrompu : le contenu reçu ne correspond pas à l'empreinte annoncée".into(),
        Error::Cancelled => "annulé".into(),
        Error::Network(_) if stage == Stage::Receive => {
            "l'ami s'est déconnecté : réessayez quand il est en ligne".into()
        }
        Error::Auth(_) if stage == Stage::Receive => "l'ami a refusé le transfert".into(),
        Error::NotFound(m) | Error::Other(m) | Error::Invalid(m) if m.to_lowercase().contains("java") => {
            "Java introuvable : installez-le ou indiquez son chemin dans les paramètres".into()
        }
        other => user_msg(other),
    }
}

/// Date UTC `AAAA-MM-JJ hh:mm:ss` (sans dépendance), pour le journal des échecs.
pub(super) fn utc_now() -> String {
    let secs =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Algorithme de Howard Hinnant (jours depuis 1970 -> date civile).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Texte technique complet d'un échec d'installation (étape, détail, cause) : jamais montré tel quel dans l'interface
/// sans action de l'utilisateur (bloc « Détails »), toujours écrit dans `join-errors.log`.
pub fn technical_details(step: &str, detail: &str, e: &Error) -> String {
    format!("étape : {step}\ndétail : {detail}\nerreur : {e}\ndebug : {e:?}")
}

pub(super) fn failed(msg: String, last: Option<TransferProgress>) -> TransferProgress {
    let base = last.unwrap_or_else(|| progress(TransferPhase::Failed));
    TransferProgress { phase: TransferPhase::Failed, error: Some(msg), speed_bps: 0, ..base }
}

impl AppState {
    /// Échec d'une étape de `run_join` : journalise TOUT (fichier + stderr), prévient l'interface (événement
    /// `transfer://error_details`) et renvoie le message court affichable (« Étape : cause » si la cause est générique).
    pub(super) fn join_fail(&self, step: &str, detail: &str, e: &Error, stage: Stage) -> String {
        let base = failure_message(e, stage);
        let short = if base == user_msg(e) { format!("{step} : {base}") } else { base };
        let details = technical_details(step, detail, e);
        tracing::warn!("join échoué ({step}) : {e:?} ({detail})");
        let log = self.paths.logs.join("join-errors.log");
        let _ = std::fs::create_dir_all(&self.paths.logs);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            use std::io::Write;
            let _ = writeln!(f, "[{}] {}\nmessage affiché : {short}\n", utc_now(), details.replace('\n', "\n  "));
        }
        self.emit_event(
            "transfer://error_details",
            &serde_json::json!({ "step": step, "message": short, "details": details, "log_file": "join-errors.log" }),
        );
        short
    }
}
