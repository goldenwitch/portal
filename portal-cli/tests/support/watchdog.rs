//! The tests' only wall time. A test is a state machine: it awaits the transitions it needs, and
//! those establish success. The watchdog never decides an outcome; when a test stalls it fails
//! it, naming each wait still pending and the state that wait is on as it is at that moment.

use std::{
    collections::BTreeMap,
    fmt::Debug,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use portal::{Observed, Settles, Unreachable};

use super::invariants::{Invariants, assert_invariants};

/// How long a test may run before the watchdog fails it.
pub const WATCHDOG: Duration = Duration::from_secs(60);

/// Shows a pending wait's state as it is when called.
type Describe = Box<dyn Fn() -> String + Send + Sync>;

/// A test's waits, labelled, so the watchdog can say which one stalled.
#[derive(Clone, Default)]
pub struct Dog(Arc<Mutex<Waits>>);

#[derive(Default)]
struct Waits {
    next: u64,
    pending: BTreeMap<u64, (String, Describe)>,
}

/// One wait in `Dog`'s list until it drops, however its future ends.
struct Pending {
    dog: Dog,
    id: u64,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.dog.waits().pending.remove(&self.id);
    }
}

impl Dog {
    /// The first state of `state`, now or later, for which `reached` holds, checked against
    /// every invariant. Panics if `state` settles, or loses its last publisher, first.
    ///
    /// `reached` must stay true once it is true: wait on fields that move one way, with `>=`,
    /// and assert `==` on the snapshot this returns.
    pub async fn reach<S>(
        &self,
        what: &str,
        state: &mut Observed<S>,
        reached: impl FnMut(&S) -> bool,
    ) -> S
    where
        S: Clone + Debug + Settles + Invariants + Send + Sync + 'static,
    {
        let _pending = self.watch(what, state);
        match state.until(reached).await {
            Ok(reached) => {
                assert_invariants(what, &reached);
                reached
            }
            Err(Unreachable(last)) => {
                panic!("{what}: unreachable, the state can no longer change: {last:?}")
            }
        }
    }

    /// The final state of `state`, checked against every invariant. Panics if its last publisher
    /// went away without settling it.
    pub async fn settled<S>(&self, what: &str, state: &mut Observed<S>) -> S
    where
        S: Clone + Debug + Settles + Invariants + Send + Sync + 'static,
    {
        let _pending = self.watch(what, state);
        let settled = state.settled().await;
        assert!(
            settled.is_settled(),
            "{what}: every publisher is gone, but the state never settled: {settled:?}"
        );
        assert_invariants(what, &settled);
        settled
    }

    /// The output of `future`, an event outside any component's state: a read, a reply, a
    /// task's end.
    pub async fn event<T>(&self, what: &str, future: impl Future<Output = T>) -> T {
        let _pending = self.pend(what, Box::new(|| "an event; no state to show".to_owned()));
        future.await
    }

    fn watch<S>(&self, what: &str, state: &Observed<S>) -> Pending
    where
        S: Clone + Debug + Settles + Send + Sync + 'static,
    {
        let state = state.clone();
        self.pend(what, Box::new(move || format!("{:?}", state.now())))
    }

    fn pend(&self, what: &str, describe: Describe) -> Pending {
        let mut waits = self.waits();
        let id = waits.next;
        waits.next += 1;
        waits.pending.insert(id, (what.to_owned(), describe));
        Pending {
            dog: self.clone(),
            id,
        }
    }

    fn waits(&self) -> MutexGuard<'_, Waits> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Each pending wait, oldest first, with its state now.
    fn report(&self) -> String {
        let waits = self.waits();
        if waits.pending.is_empty() {
            return "no wait through the watchdog was pending".to_owned();
        }
        waits
            .pending
            .values()
            .map(|(what, describe)| format!("- {what}: {}", describe()))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Runs the test `body` under the watchdog: it fails the test after `WATCHDOG`, reporting every
/// wait still pending, and is the only wall time a test has.
pub async fn watched<F: Future<Output = ()>>(test: &str, body: impl FnOnce(Dog) -> F) {
    let dog = Dog::default();
    let body = body(dog.clone());
    tokio::pin!(body);
    // The body stays alive past the deadline, so its pending waits can still be read.
    #[expect(
        clippy::disallowed_methods,
        reason = "the watchdog is the tests' one clock, and it only reports a stall"
    )]
    let finished = tokio::time::timeout(WATCHDOG, &mut body).await;
    if finished.is_err() {
        panic!(
            "{test}: the watchdog fired after {} s; waiting on:\n{}",
            WATCHDOG.as_secs(),
            dog.report()
        );
    }
}
