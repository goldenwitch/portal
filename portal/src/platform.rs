//! The platform adapters a hosted Portal draws on.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portal_core::{entropy::Entropy, failure::Failure};
#[cfg(feature = "manual-clock")]
use tokio::sync::watch;

/// Secure entropy from the operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), Failure> {
        getrandom::fill(bytes).map_err(|_| Failure::InvalidState)
    }
}

/// Milliseconds on the portal's own clock, which round ticks, publication expiry, window
/// liveness, and catcher staleness run on; budgets, deadlines, and patience run on the
/// runtime's timer. The system clock when the portal opened, advanced by the monotonic clock
/// since, so it never moves backward.
#[derive(Debug, Clone)]
pub struct Clock(Source);

#[derive(Debug, Clone)]
enum Source {
    System {
        origin_ms: i64,
        origin: Instant,
    },
    #[cfg(feature = "manual-clock")]
    Manual(watch::Receiver<i64>),
}

impl Clock {
    pub(crate) fn new() -> Result<Self, Failure> {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Failure::ClockUnavailable)?;
        Ok(Self(Source::System {
            origin_ms: i64::try_from(since_epoch.as_millis())
                .map_err(|_| Failure::ClockUnavailable)?,
            origin: Instant::now(),
        }))
    }

    /// A clock that moves only when its `ManualTime` advances it.
    #[cfg(feature = "manual-clock")]
    #[doc(hidden)]
    pub fn manual(start_ms: i64) -> (Self, ManualTime) {
        let (sender, receiver) = watch::channel(start_ms);
        (Self(Source::Manual(receiver)), ManualTime(sender))
    }

    pub(crate) fn now_ms(&self) -> i64 {
        match &self.0 {
            Source::System { origin_ms, origin } => {
                let elapsed = i64::try_from(origin.elapsed().as_millis()).unwrap_or(i64::MAX);
                origin_ms.saturating_add(elapsed)
            }
            #[cfg(feature = "manual-clock")]
            Source::Manual(now) => *now.borrow(),
        }
    }

    /// Returns only once `now_ms() >= ms`.
    pub(crate) async fn sleep_until_ms(&self, ms: i64) {
        match &self.0 {
            // The clock is read again after every wake, so rounding never ends a sleep early.
            Source::System { .. } => loop {
                let ahead = ms.saturating_sub(self.now_ms());
                if ahead <= 0 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(ahead.unsigned_abs())).await;
            },
            #[cfg(feature = "manual-clock")]
            Source::Manual(now) => {
                let mut now = now.clone();
                if now.wait_for(|now| *now >= ms).await.is_err() {
                    // Time no longer moves.
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

/// The hand that moves a manual clock.
#[cfg(feature = "manual-clock")]
#[doc(hidden)]
#[derive(Debug)]
pub struct ManualTime(watch::Sender<i64>);

#[cfg(feature = "manual-clock")]
impl ManualTime {
    pub fn advance_ms(&self, by: u64) {
        let by = i64::try_from(by).unwrap_or(i64::MAX);
        self.0.send_modify(|now| *now = now.saturating_add(by));
    }
}

/// How far on tokio's timer puts a sleep without end: no deadline reaches it, and tokio counts
/// on every platform's monotonic clock holding it, where a century overflows on FreeBSD.
const THIRTY_YEARS: Duration = Duration::from_secs(30 * 365 * 24 * 60 * 60);

/// `at + by`, or thirty years on when a manifest's duration does not fit the clock.
pub(crate) fn later(at: tokio::time::Instant, by: Duration) -> tokio::time::Instant {
    at.checked_add(by).unwrap_or_else(|| at + THIRTY_YEARS)
}

/// Awaits `future`, or never resolves when there is none.
pub(crate) async fn or_never<T>(future: Option<impl Future<Output = T>>) -> T {
    match future {
        Some(future) => future.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_past_the_clock_ends_thirty_years_on() {
        let at = tokio::time::Instant::now();
        let second = Duration::from_secs(1);
        assert_eq!(later(at, second) - at, second);
        assert_eq!(later(at, Duration::MAX) - at, THIRTY_YEARS);
    }

    #[cfg(feature = "manual-clock")]
    #[tokio::test]
    async fn a_manual_clock_sleeps_until_it_is_advanced_to_the_mark() {
        let (clock, time) = Clock::manual(1_000);
        let sleeper = clock.clone();
        let woke = tokio::spawn(async move { sleeper.sleep_until_ms(1_100).await });
        time.advance_ms(99);
        assert_eq!(clock.now_ms(), 1_099);
        tokio::task::yield_now().await;
        assert!(!woke.is_finished(), "woke 1 ms early");
        time.advance_ms(1);
        woke.await.unwrap();
        clock.sleep_until_ms(1_100).await;
    }
}
