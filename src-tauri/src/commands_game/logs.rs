//! Journal du jeu : lots de lignes envoyés à l'interface et lecture de la fin du fichier.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use super::instances::check_id;
use crate::state::AppState;

/// Taille max renvoyée par `instances_logs`.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;

/// Les lignes de sortie du jeu sont regroupées : 10 évènements `launch://log` par seconde au plus.
pub const LOG_FLUSH_EVERY: Duration = Duration::from_millis(100);

/// Borne d'un lot (lignes les plus anciennes abandonnées au-delà).
pub(super) const MAX_BATCH_LINES: usize = 500;

pub(super) const MAX_LINE_CHARS: usize = 4000;

#[derive(Serialize)]
pub(super) struct LogEvent<'a> {
    id: &'a str,
    line: &'a str,
}

/// Accumule les lignes du jeu entre deux envois.
#[derive(Default)]
pub struct LogBatcher {
    lines: Vec<String>,
}

impl LogBatcher {
    pub fn push(&mut self, line: &str) {
        if self.lines.len() >= MAX_BATCH_LINES {
            self.lines.remove(0);
        }
        let l = if line.chars().count() > MAX_LINE_CHARS {
            line.chars().take(MAX_LINE_CHARS).collect()
        } else {
            line.to_string()
        };
        self.lines.push(l);
    }

    /// Lignes accumulées, jointes par `\n` ; `None` si vide.
    pub fn take(&mut self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let out = self.lines.join("\n");
        self.lines.clear();
        Some(out)
    }
}

/// Fin du fichier (max `max` octets), coupée sur une ligne entière.
pub fn tail_file(path: &Path, max: u64) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    if start > 0 {
        // Premier morceau probablement coupé en milieu de ligne : on le jette.
        match buf.iter().position(|&b| b == b'\n') {
            Some(i) => buf.drain(..=i).for_each(drop),
            None => buf.clear(),
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

impl AppState {
    pub(crate) fn emit_logs(&self, id: &str, batch: &mut LogBatcher) {
        if let Some(line) = batch.take() {
            self.emit_event("launch://log", &LogEvent { id, line: &line });
        }
    }

    /// Fin du dernier log (`latest.log`, sinon sa rotation `.old`) ; chaîne vide s'il n'y en a pas.
    pub fn instances_logs(&self, id: &str) -> Result<String, String> {
        check_id(id)?;
        let dir = self.paths.logs.join(id);
        for name in ["latest.log", "latest.log.old"] {
            let p = dir.join(name);
            if p.is_file() {
                return tail_file(&p, MAX_LOG_BYTES).map_err(|_| "impossible de lire les logs".to_string());
            }
        }
        Ok(String::new())
    }
}
