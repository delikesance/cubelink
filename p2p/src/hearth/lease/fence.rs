//! Horloges et auto-exclusion après veille.

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use super::{Lease, ProbeRound, FENCE_SKEW, LEASE_TTL_SECS};
use crate::hearth::version::VersionPoint;

// ---------------------------------------------------------------------------------------------------------
// Auto-exclusion après veille
// ---------------------------------------------------------------------------------------------------------

/// Horloges injectables (tests purs de l'auto-exclusion).
pub trait Clock: Send + Sync {
    /// Horloge murale.
    fn wall(&self) -> SystemTime;
    /// Horloge monotone.
    fn mono(&self) -> Instant;
}

/// Les vraies horloges.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
    fn mono(&self) -> Instant {
        Instant::now()
    }
}

/// Horloges que l'on fait avancer à la main : `advance` avance les deux, `advance_wall` seulement la murale (veille :
/// l'horloge monotone ne compte pas le sommeil, la murale si).
#[derive(Debug)]
pub struct ManualClock {
    state: Mutex<(SystemTime, Instant)>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self { state: Mutex::new((SystemTime::now(), Instant::now())) }
    }
}

impl ManualClock {
    pub fn advance(&self, by: Duration) {
        let mut s = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        s.0 += by;
        s.1 += by;
    }
    pub fn advance_wall(&self, by: Duration) {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0 += by;
    }
    pub fn rewind_wall(&self, by: Duration) {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0 -= by;
    }
}

impl Clock for ManualClock {
    fn wall(&self) -> SystemTime {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0
    }
    fn mono(&self) -> Instant {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1
    }
}

/// Pourquoi un hôte ne doit pas renouveler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceReason {
    /// L'horloge murale et l'horloge monotone ne comptent pas le même temps (veille, horloge changée) : écart en secondes.
    ClockSkew { skew_secs: u64 },
    /// Plus de `ttl` s depuis le dernier renouvellement : notre bail a expiré chez les autres.
    Stale { elapsed_secs: u64 },
}

/// Verdict avant un renouvellement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceVerdict {
    Renew,
    /// Ne pas renouveler : une ronde `Hello` décide de la suite.
    Excluded(FenceReason),
}

/// Mémoire du dernier renouvellement d'un hôte (horloges murale et monotone).
#[derive(Debug, Clone, Copy)]
pub struct HostFence {
    wall: SystemTime,
    mono: Instant,
}

impl HostFence {
    pub fn new(clock: &dyn Clock) -> Self {
        Self { wall: clock.wall(), mono: clock.mono() }
    }

    /// Note un renouvellement.
    pub fn mark(&mut self, clock: &dyn Clock) {
        *self = Self::new(clock);
    }

    /// Écarts depuis le dernier renouvellement, en secondes : `(murale signée, monotone)`.
    pub fn gaps(&self, clock: &dyn Clock) -> (i64, u64) {
        let wall = match clock.wall().duration_since(self.wall) {
            Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_secs()).unwrap_or(i64::MAX),
        };
        (wall, clock.mono().saturating_duration_since(self.mono).as_secs())
    }

    /// Faut-il renouveler ? Non si l'écart entre les deux horloges dépasse [`FENCE_SKEW`], ou si plus de
    /// [`LEASE_TTL_SECS`] s se sont écoulées (mesure monotone **ou** murale : un sommeil que la monotone ne compte pas
    /// est vu par la murale).
    pub fn check(&self, clock: &dyn Clock) -> FenceVerdict {
        let (wall, mono) = self.gaps(clock);
        let skew = wall.abs_diff(i64::try_from(mono).unwrap_or(i64::MAX));
        if skew > FENCE_SKEW.as_secs() {
            return FenceVerdict::Excluded(FenceReason::ClockSkew { skew_secs: skew });
        }
        let elapsed = mono.max(u64::try_from(wall).unwrap_or(0));
        if elapsed > u64::from(LEASE_TTL_SECS) {
            return FenceVerdict::Excluded(FenceReason::Stale { elapsed_secs: elapsed });
        }
        FenceVerdict::Renew
    }
}

/// Que faire après la ronde `Hello` d'un hôte exclu : un autre bail ou une version plus récente existe (arrêter, publier
/// la session comme branche sans bail), sinon reprendre avec un nouveau `lease_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceAction {
    StopAndFork,
    Resume,
}

/// Décision d'un hôte exclu d'après la ronde : un autre bail valide, ou un membre dont la version est plus avancée que
/// la pointe de ma partie (`tip`).
pub fn fence_action(other_leases: &[Lease], round: &ProbeRound, tip: Option<VersionPoint>) -> FenceAction {
    let newer = round.answers.iter().any(|m| m.latest > tip);
    if !other_leases.is_empty() || newer {
        FenceAction::StopAndFork
    } else {
        FenceAction::Resume
    }
}
