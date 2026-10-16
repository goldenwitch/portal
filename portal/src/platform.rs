//! The platform adapters a hosted Portal draws on: secure entropy from the operating system and
//! a clock that only moves forward.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portal_core::{
    entropy::{Entropy, EntropyUnavailable},
    failure::Failure,
};

/// Secure entropy from the operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyUnavailable> {
        getrandom::fill(bytes).map_err(|_| EntropyUnavailable)
    }
}

/// Milliseconds on the portal's own clock: the system clock when the portal opened, advanced
/// by the monotonic clock since, so it never moves backward.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    origin_ms: i64,
    origin: Instant,
}

impl Clock {
    pub fn new() -> Result<Self, Failure> {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Failure::ClockUnavailable)?;
        Ok(Self {
            origin_ms: i64::try_from(since_epoch.as_millis())
                .map_err(|_| Failure::ClockUnavailable)?,
            origin: Instant::now(),
        })
    }

    /// The instant this clock reads `ms`, for timers on its readings.
    pub(crate) fn instant_of(&self, ms: i64) -> tokio::time::Instant {
        let ahead = ms.saturating_sub(self.now_ms()).max(0) as u64;
        later(tokio::time::Instant::now(), Duration::from_millis(ahead))
    }

    pub fn now_ms(&self) -> i64 {
        let elapsed = i64::try_from(self.origin.elapsed().as_millis()).unwrap_or(i64::MAX);
        self.origin_ms.saturating_add(elapsed)
    }
}

/// `at + by`, or a time no deadline reaches when a manifest's duration does not fit the clock.
pub(crate) fn later(at: tokio::time::Instant, by: Duration) -> tokio::time::Instant {
    const CENTURY: Duration = Duration::from_secs(100 * 365 * 24 * 60 * 60);
    at.checked_add(by)
        .or_else(|| at.checked_add(CENTURY))
        .unwrap_or(at)
}
