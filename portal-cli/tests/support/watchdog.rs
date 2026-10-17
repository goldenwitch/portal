//! The tests' only wall time. A test is a state machine: it awaits the transitions it needs, and
//! those establish success. The watchdog never decides an outcome; when a test stalls it fails
//! it, naming each wait still pending, the last one that finished, and the state of every
//! component the test showed it, each as it is at that moment.

use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use portal::{Contract, Observed, Unreachable};
use tokio::sync::Semaphore;

use super::invariants::{Invariants, assert_invariants};

/// How long a test may run before the watchdog fails it.
pub const WATCHDOG: Duration = Duration::from_secs(60);

/// The cores one test's portals keep busy: Step 7 has every catcher read as often as it can, so
/// on loopback two portals' catchers and the Dropspots they read saturate about three and a half.
const CORES_PER_TEST: usize = 4;

/// Turns to run a watched test, as many as the machine has cores for, so no test's Dropspot
/// requests starve behind another's catchers.
static TURNS: LazyLock<Semaphore> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    Semaphore::new((cores / CORES_PER_TEST).max(1))
});

/// Shows a state as it is when called.
type Describe = Box<dyn Fn() -> String + Send + Sync>;

/// A test's waits, labelled, and the components it shows, so the watchdog can say which wait
/// stalled and why.
#[derive(Clone, Default)]
pub struct Dog(Arc<Mutex<Waits>>);

#[derive(Default)]
struct Waits {
    next: u64,
    /// Each pending wait's label, and the state it waits on, if any.
    pending: BTreeMap<u64, (String, Option<Describe>)>,
    /// The label of the last wait that finished.
    finished: Option<String>,
    /// The components the test showed, labelled.
    shown: Vec<(String, Describe)>,
}

/// One wait in `Dog`'s list until it drops, however its future ends.
struct Pending {
    dog: Dog,
    id: u64,
}

impl Pending {
    /// The wait finished: it leaves the list as the last one that did.
    fn finish(self) {
        let mut waits = self.dog.waits();
        if let Some((what, _)) = waits.pending.remove(&self.id) {
            waits.finished = Some(what);
        }
    }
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
        S: Contract + Invariants,
    {
        let pending = self.pend(what, Some(describe(state)));
        let reached = state.until(reached).await;
        pending.finish();
        match reached {
            Ok(reached) => {
                assert_invariants(what, &reached);
                reached
            }
            Err(Unreachable(last)) => {
                panic!("{what}: unreachable, the state can no longer change: {last:?}")
            }
        }
    }

    /// The state once `state`'s status has changed to `status`, at any time since it began,
    /// checked against every invariant. Panics if it settles, or loses its last publisher, first.
    pub async fn wait_for<S>(&self, what: &str, state: &mut Observed<S>, status: S::Status) -> S
    where
        S: Contract + Invariants,
    {
        let pending = self.pend(what, Some(describe(state)));
        let changed = state.wait_for(status).await;
        pending.finish();
        match changed {
            Ok(changed) => {
                assert_invariants(what, &changed);
                changed
            }
            Err(Unreachable(last)) => {
                panic!("{what}: unreachable, the state settled without it: {last:?}")
            }
        }
    }

    /// The final state of `state`, checked against every invariant. Panics if its last publisher
    /// went away without settling it.
    pub async fn settled<S>(&self, what: &str, state: &mut Observed<S>) -> S
    where
        S: Contract + Invariants,
    {
        let pending = self.pend(what, Some(describe(state)));
        let settled = state.settled().await;
        pending.finish();
        assert!(
            settled.is_settled(),
            "{what}: every publisher is gone, but the state never settled: {settled:?}"
        );
        assert_invariants(what, &settled);
        settled
    }

    /// The output of `future`, an event outside any component's state: a read, a reply, a
    /// task's end. The components shown explain it if it stalls.
    pub async fn event<T>(&self, what: &str, future: impl Future<Output = T>) -> T {
        let pending = self.pend(what, None);
        let output = future.await;
        pending.finish();
        output
    }

    /// `event`, for a wait that keeps its own account of what it has seen: `describe` shows it.
    pub async fn event_showing<T>(
        &self,
        what: &str,
        describe: impl Fn() -> String + Send + Sync + 'static,
        future: impl Future<Output = T>,
    ) -> T {
        let pending = self.pend(what, Some(Box::new(describe)));
        let output = future.await;
        pending.finish();
        output
    }

    /// Shows `state` in the report for the rest of the test, and returns it: a component whose
    /// state explains a stall, whichever wait stalls.
    pub fn show<S>(&self, what: &str, state: Observed<S>) -> Observed<S>
    where
        S: Contract,
    {
        self.waits().shown.push((what.to_owned(), describe(&state)));
        state
    }

    fn pend(&self, what: &str, describe: Option<Describe>) -> Pending {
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

    /// Each pending wait, oldest first, with the state it waits on now; the last wait that
    /// finished; and each component shown, with its state now.
    fn report(&self) -> String {
        let waits = self.waits();
        let mut report = if waits.pending.is_empty() {
            "no wait through the watchdog was pending".to_owned()
        } else {
            let pending = waits
                .pending
                .values()
                .map(|(what, describe)| match describe {
                    Some(describe) => format!("- {what}: {}", describe()),
                    None => format!("- {what}"),
                });
            format!("waiting on:\n{}", lines(pending))
        };
        report.push_str(&format!(
            "\nthe last wait that finished: {}",
            waits.finished.as_deref().unwrap_or("none")
        ));
        if !waits.shown.is_empty() {
            let shown = waits
                .shown
                .iter()
                .map(|(what, describe)| format!("- {what}: {}", describe()));
            report.push_str(&format!("\nshown:\n{}", lines(shown)));
        }
        report
    }
}

/// Shows `state` as it is when called.
fn describe<S>(state: &Observed<S>) -> Describe
where
    S: Contract,
{
    let state = state.clone();
    Box::new(move || format!("{state:?}"))
}

fn lines(lines: impl Iterator<Item = String>) -> String {
    lines.collect::<Vec<_>>().join("\n")
}

/// Runs the test `body` on a multi-thread runtime it owns, under the watchdog: it fails the test
/// after `WATCHDOG`, reporting every wait still pending, and is the only wall time a test has.
/// The test first waits for its turn, which the watchdog does not count. The panic is raised on
/// the test's own thread, which names the test.
pub fn watched<F: Future<Output = ()>>(body: impl FnOnce(Dog) -> F) {
    let runtime = tokio::runtime::Runtime::new().expect("a test runtime builds");
    runtime.block_on(async {
        let _turn = TURNS.acquire().await.expect("the turns are never closed");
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
                "the watchdog fired after {} s; {}",
                WATCHDOG.as_secs(),
                dog.report()
            );
        }
    });
}
