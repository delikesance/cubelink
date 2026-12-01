//! Délai d'inactivité d'un transfert : activité observée, message d'échec et chien de garde.

use std::sync::atomic::Ordering;
use std::time::Duration;

use core_lib::types::{Error, Result as CoreResult};

/// Délai laissé au transfert pour s'arrêter proprement après l'annulation d'inactivité.
pub(super) const WATCHDOG_GRACE: Duration = Duration::from_secs(5);

/// Instant de la dernière activité, en millisecondes depuis la création.
pub struct Activity {
    start: std::time::Instant,
    last_ms: std::sync::atomic::AtomicU64,
}

impl Activity {
    pub fn new() -> Self {
        Self { start: std::time::Instant::now(), last_ms: std::sync::atomic::AtomicU64::new(0) }
    }
    pub fn touch(&self) {
        self.last_ms.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    pub fn idle(&self) -> Duration {
        Duration::from_millis(
            (self.start.elapsed().as_millis() as u64).saturating_sub(self.last_ms.load(Ordering::Relaxed)),
        )
    }
}

impl Default for Activity {
    fn default() -> Self {
        Self::new()
    }
}

/// Message d'échec d'un transfert figé.
pub fn inactivity_message(d: Duration) -> String {
    format!(
        "le transfert est figé : aucune donnée reçue depuis {} s. L'ami est peut-être déconnecté ou a redémarré son partage : vérifiez qu'il est en ligne, puis réessayez",
        d.as_secs()
    )
}

/// Exécute `fut` en surveillant l'inactivité. Après `inactivity` sans activité (hors pause), appelle `cancel`
/// puis laisse `grace` pour s'arrêter ; renvoie alors `Error::Other(inactivity_message)`.
pub async fn run_with_watchdog<T>(
    fut: impl std::future::Future<Output = CoreResult<T>>,
    activity: &Activity,
    paused: impl Fn() -> bool,
    cancel: impl Fn(),
    inactivity: Duration,
    poll: Duration,
    grace: Duration,
) -> CoreResult<T> {
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(poll);
    let mut fired: Option<std::time::Instant> = None;
    loop {
        tokio::select! {
            r = &mut fut => {
                return match (r, fired) {
                    (Err(_), Some(_)) => Err(Error::Other(inactivity_message(inactivity))),
                    (r, _) => r,
                };
            }
            _ = tick.tick() => {
                if let Some(t) = fired {
                    if t.elapsed() >= grace {
                        return Err(Error::Other(inactivity_message(inactivity)));
                    }
                } else if paused() {
                    activity.touch();
                } else if activity.idle() >= inactivity {
                    fired = Some(std::time::Instant::now());
                    cancel();
                }
            }
        }
    }
}
