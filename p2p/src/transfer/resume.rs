//! Tâche N13 : reprise après coupure, couche autonome par-dessus `BlobTransport` (send.rs) et le magasin.
//!
//! Journal `<store_root>/.transfers/<id>.json` (écriture atomique), fichiers partiels
//! `<store_root>/.tmp/<sha256>.resume.part`. Le journal n'est JAMAIS cru sur parole : à chaque
//! tentative, le préfixe déjà présent est re-haché et comparé au hash du journal ; en cas de doute le
//! partiel est supprimé. Le sha256 final et la taille du manifeste sont toujours vérifiés.
//! Intégrité : jamais de nouvelle tentative (`Error::Integrity`), ni pour `Error::Cancelled`.

mod journal;
mod receive;
mod run;
#[cfg(test)]
mod tests;

pub use journal::purge_orphans;
pub use receive::ResumableReceive;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::transfer::recv::RecvOptions;

/// Version du format de journal ; un autre numéro est ignoré.
pub const JOURNAL_VERSION: u32 = 1;
/// Âge par défaut au-delà duquel un journal orphelin est purgé : 7 jours.
pub const DEFAULT_ORPHAN_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// Backoff exponentiel plafonné avec gigue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RetryPolicy {
    /// Nombre maximal de nouvelles tentatives consécutives sans progrès.
    pub max_retries: u32,
    pub base: Duration,
    pub cap: Duration,
    /// Gigue relative, 0.0 à 1.0 : le délai varie de ±`jitter`.
    pub jitter: f64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_retries: 8, base: Duration::from_millis(500), cap: Duration::from_secs(30), jitter: 0.25 }
    }
}

impl RetryPolicy {
    /// Délai avant la nouvelle tentative `retry` (0 = première) ; `unit` dans [0, 1] pilote la gigue.
    pub fn delay_for(&self, retry: u32, unit: f64) -> Duration {
        let raw = self.base.as_secs_f64() * 2f64.powi(retry.min(30) as i32);
        let j = self.jitter.clamp(0.0, 1.0);
        let factor = 1.0 + j * (2.0 * unit.clamp(0.0, 1.0) - 1.0);
        Duration::from_secs_f64((raw * factor).min(self.cap.as_secs_f64()).max(0.0))
    }
}

/// Attente injectable (temps simulé en test).
pub type SleepFn = Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Configuration d'un transfert reprenable.
#[derive(Clone)]
pub struct ResumeConfig {
    pub opts: RecvOptions,
    pub retry: RetryPolicy,
    pub orphan_max_age: Duration,
    pub sleeper: SleepFn,
}

impl Default for ResumeConfig {
    fn default() -> Self {
        Self {
            opts: RecvOptions::default(),
            retry: RetryPolicy::default(),
            orphan_max_age: DEFAULT_ORPHAN_MAX_AGE,
            sleeper: Arc::new(|d| Box::pin(tokio::time::sleep(d))),
        }
    }
}

/// État observable du transfert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Idle,
    Running,
    Paused,
    Done,
    Cancelled,
    Failed,
}
