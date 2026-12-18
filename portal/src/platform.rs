// SPDX-License-Identifier: BUSL-1.1
//! The platform adapters a hosted Portal draws on.

use std::time::Duration;

use portal_core::{entropy::Entropy, failure::Failure};
#[cfg(feature = "testing")]
use tokio::sync::watch;
use tokio::time::Instant;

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
/// runtime's timer. It counts from when the portal opened, on the monotonic clock, so it never
/// moves backward. No value of it leaves the process, so it needs no other origin.
///
/// The monotonic clock is the one Tokio's timer reads, so a runtime whose clock is paused
/// (`tokio::time::pause`) holds this clock still with it. With the `testing` feature,
/// `Clock::manual` makes a clock that moves only when the test moves it.
#[derive(Debug, Clone)]
pub struct Clock(Source);

#[derive(Debug, Clone)]
enum Source {
    /// Since this instant.
    Monotonic(Instant),
    #[cfg(feature = "testing")]
    Manual(watch::Receiver<i64>),
}

impl Clock {
    pub(crate) fn new() -> Self {
        Self(Source::Monotonic(Instant::now()))
    }

    /// A clock that reads `start_ms` until its `ManualTime` advances it, and moves only then.
    /// Pass it to `testing::Member::from_key_with`, or to `testing::Network::member_with`, so
    /// that the member's round ticks, publication expiry, window liveness, and catcher
    /// staleness happen exactly when a test moves the clock. Budgets, deadlines, and patience
    /// still run on the runtime's timer: pause Tokio's clock for those.
    ///
    /// A clock whose `ManualTime` is dropped stands still for good.
    #[cfg(feature = "testing")]
    pub fn manual(start_ms: i64) -> (Self, ManualTime) {
        let (sender, receiver) = watch::channel(start_ms);
        (Self(Source::Manual(receiver)), ManualTime(sender))
    }

    pub(crate) fn now_ms(&self) -> i64 {
        match &self.0 {
            Source::Monotonic(origin) => {
                i64::try_from(origin.elapsed().as_millis()).unwrap_or(i64::MAX)
            }
            #[cfg(feature = "testing")]
            Source::Manual(now) => *now.borrow(),
        }
    }

    /// Returns only once `now_ms() >= ms`.
    pub(crate) async fn sleep_until_ms(&self, ms: i64) {
        match &self.0 {
            // The clock is read again after every wake, so rounding never ends a sleep early.
            Source::Monotonic(_) => loop {
                let ahead = ms.saturating_sub(self.now_ms());
                if ahead <= 0 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(ahead.unsigned_abs())).await;
            },
            #[cfg(feature = "testing")]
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

/// The hand that moves a manual clock, from `Clock::manual`. Every clone of that clock moves
/// with it.
#[cfg(feature = "testing")]
#[derive(Debug)]
pub struct ManualTime(watch::Sender<i64>);

#[cfg(feature = "testing")]
impl ManualTime {
    /// The time the clock reads, in milliseconds.
    pub fn now_ms(&self) -> i64 {
        *self.0.borrow()
    }

    /// Moves the clock `by` milliseconds forward, waking everything of the portal's that waits
    /// on a time the clock now reaches.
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

    #[tokio::test(start_paused = true)]
    async fn the_monotonic_clock_stands_still_and_moves_with_a_paused_runtime_clock() {
        let clock = Clock::new();
        let at = clock.now_ms();
        tokio::task::yield_now().await;
        assert_eq!(clock.now_ms(), at, "wall time does not move it");
        tokio::time::advance(Duration::from_millis(250)).await;
        assert_eq!(clock.now_ms(), at + 250);
        // The runtime's clock jumps to the sleep's end, and the portal clock with it.
        clock.sleep_until_ms(at + 1_000).await;
        assert_eq!(clock.now_ms(), at + 1_000);
    }

    #[cfg(feature = "testing")]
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
