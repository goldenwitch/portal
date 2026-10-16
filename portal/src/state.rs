//! A component's state as a contract. Each component authors its statuses and the table of
//! moves between them; its status moves only through `transition`, which checks that table, and
//! every move and failure is journaled in the same send, so waits replay the journal and never
//! miss a status however briefly it was held. No snapshot is ever torn, and a state that settles
//! never changes again.

use std::{
    error::Error as StdError,
    fmt,
    ops::Deref,
    sync::{Arc, Weak},
};

use portal_core::failure::Failure;
use tokio::sync::watch;

use crate::Error;

/// A component's statuses and the transitions between them: each component authors its own
/// table.
pub trait Status: Copy + Eq + fmt::Debug + Send + Sync + 'static {
    /// Whether `self → to` is a valid transition. A transition to the same status never asks:
    /// it is a no-op.
    fn is_valid(self, to: Self) -> bool;
}

/// A component's state: its status, the fields published with it, and when it is final.
pub trait Contract: Clone + PartialEq + fmt::Debug + Send + Sync + 'static {
    type Status: Status;
    fn status(&self) -> Self::Status;
    fn set_status(&mut self, status: Self::Status);
    /// Once true, no field changes again.
    fn is_settled(&self) -> bool;
}

/// One event of a component's journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<S> {
    /// The component's status changed to this; the journal begins with its first.
    StatusChanged(S),
    /// The component failed in this category.
    FailureOccurred(Failure),
}

/// A component's state and its journal, published together.
type Journaled<C> = (C, Vec<Event<<C as Contract>::Status>>);

/// A component's state as its observers see it, now or once it reaches a condition.
pub struct Observed<C: Contract>(watch::Receiver<Journaled<C>>);

impl<C: Contract> Clone for Observed<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C: Contract> fmt::Debug for Observed<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (state, journal) = &*self.0.borrow();
        formatter
            .debug_struct("Observed")
            .field("state", state)
            .field("journal", journal)
            .finish()
    }
}

impl<C: Contract> Observed<C> {
    /// The state now.
    pub fn now(&self) -> C {
        self.0.borrow().0.clone()
    }

    /// Every status the component changed to and every failure that occurred, in order.
    pub fn journal(&self) -> Vec<Event<C::Status>> {
        self.0.borrow().1.clone()
    }

    /// The state once the component's status has changed to `status`, at any time since it
    /// began: the journal is replayed. `Unreachable` once it settles, or every publisher is
    /// gone, first.
    pub async fn wait_for(&mut self, status: C::Status) -> Result<C, Unreachable<C>> {
        self.first(|event| *event == Event::StatusChanged(status))
            .await
            .map(|(state, _)| state)
    }

    /// The first failure that occurred, at any time since the component began. `Unreachable`
    /// once it settles, or every publisher is gone, without one.
    pub async fn wait_for_failure(&mut self) -> Result<Failure, Unreachable<C>> {
        self.first(|event| matches!(event, Event::FailureOccurred(_)))
            .await
            .map(|(_, event)| match event {
                Event::FailureOccurred(failure) => failure,
                Event::StatusChanged(_) => unreachable!("matched a failure"),
            })
    }

    /// The first state, now or later, for which `reached` holds, or `Unreachable` with the
    /// state once it settles, or every publisher is gone, without `reached` having held.
    ///
    /// It sees states, not the journal: a condition that can stop holding may miss a state held
    /// briefly, which `wait_for` never does. `reached` must be pure, and must not lock or
    /// await: it runs under the cell's read lock.
    pub async fn until(
        &mut self,
        mut reached: impl FnMut(&C) -> bool,
    ) -> Result<C, Unreachable<C>> {
        let mut held = false;
        let waited = self
            .0
            .wait_for(|(state, _)| {
                held = reached(state);
                held || state.is_settled()
            })
            .await
            .map(|journaled| journaled.0.clone());
        match waited {
            Ok(state) if held => Ok(state),
            Ok(state) => Err(Unreachable(state)),
            Err(_) => Err(Unreachable(self.now())),
        }
    }

    /// The final state, or the last one if every publisher is gone first.
    pub async fn settled(&mut self) -> C {
        let settled = self
            .0
            .wait_for(|(state, _)| state.is_settled())
            .await
            .map(|journaled| journaled.0.clone());
        settled.unwrap_or_else(|_| self.now())
    }

    /// The state, and the first event `matches` accepts, from the journal's start.
    async fn first(
        &mut self,
        mut matches: impl FnMut(&Event<C::Status>) -> bool,
    ) -> Result<(C, Event<C::Status>), Unreachable<C>> {
        let mut found = None;
        let waited = self
            .0
            .wait_for(|(state, journal)| {
                found = journal.iter().copied().find(&mut matches);
                found.is_some() || state.is_settled()
            })
            .await
            .map(|journaled| journaled.0.clone());
        match (waited, found) {
            (Ok(state), Some(event)) => Ok((state, event)),
            (Ok(state), None) => Err(Unreachable(state)),
            (Err(_), _) => Err(Unreachable(self.now())),
        }
    }
}

/// A condition that can no longer hold: the state it settled in, or was left in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreachable<T>(pub T);

impl<T: fmt::Debug> fmt::Display for Unreachable<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the state settled without reaching the condition: {:?}",
            self.0
        )
    }
}

impl<T: fmt::Debug> StdError for Unreachable<T> {}

/// Counters that only grow, summed field by field.
pub(crate) trait Counts: Copy + Default + PartialEq + Send + Sync + 'static {
    /// How far each counter grew since `earlier`.
    fn since(&self, earlier: &Self) -> Self;
    fn add(&mut self, delta: &Self);
}

impl Counts for () {
    fn since(&self, _: &Self) -> Self {}

    fn add(&mut self, _: &Self) {}
}

/// Implements `Counts` for a struct of `u64` counters.
macro_rules! counts {
    ($type:ty { $($field:ident),+ $(,)? }) => {
        impl $crate::state::Counts for $type {
            fn since(&self, earlier: &Self) -> Self {
                Self { $($field: self.$field.saturating_sub(earlier.$field)),+ }
            }

            fn add(&mut self, delta: &Self) {
                $(self.$field = self.$field.saturating_add(delta.$field);)+
            }
        }
    };
}
pub(crate) use counts;

/// A component's state: its contract, and the counters a sink may sum elsewhere.
pub(crate) trait Component: Contract {
    type Counts: Counts;
    fn counts(&self) -> &Self::Counts;
}

/// Applies a component's counter deltas to one field of another cell.
pub(crate) type Sink<C> = Arc<dyn Fn(&C) + Send + Sync>;

/// One component's state cell, and the sink its counter deltas also go to.
pub(crate) struct Cell<C: Component> {
    sender: watch::Sender<Journaled<C>>,
    sink: Option<Sink<C::Counts>>,
}

impl<C: Component> Cell<C> {
    pub(crate) fn new(initial: C, sink: Option<Sink<C::Counts>>) -> Self {
        let journal = vec![Event::StatusChanged(initial.status())];
        Self {
            sender: watch::Sender::new((initial, journal)),
            sink,
        }
    }

    pub(crate) fn observe(&self) -> Observed<C> {
        Observed(self.sender.subscribe())
    }

    pub(crate) fn now(&self) -> C {
        self.sender.borrow().0.clone()
    }

    /// Changes fields other than the status, in one send that wakes observers only if a field
    /// changed. A settled state ignores it.
    pub(crate) fn update(&self, change: impl FnOnce(&mut C)) {
        self.send(None, |state| {
            if state.is_settled() {
                return Err(());
            }
            let status = state.status();
            change(state);
            debug_assert_eq!(state.status(), status, "only `transition` moves the status");
            Ok(())
        });
    }

    /// Changes the status to `to`, applying `change` in the same send, and journals it. A
    /// transition to the status it is in is a no-op: `Ok(false)`, and `change` does not run. An
    /// invalid transition, or any once settled, changes nothing: `InvalidState`.
    pub(crate) fn transition(
        &self,
        to: C::Status,
        change: impl FnOnce(&mut C),
    ) -> Result<bool, Error> {
        let mut changed = Ok(false);
        self.send(Some(Event::StatusChanged(to)), |state| {
            let from = state.status();
            if from == to {
                return Err(());
            }
            if state.is_settled() || !from.is_valid(to) {
                changed = Err(Error::new(
                    Failure::InvalidState,
                    format!("invalid transition: {from:?} → {to:?}"),
                ));
                return Err(());
            }
            state.set_status(to);
            change(state);
            changed = Ok(true);
            Ok(())
        });
        changed
    }

    /// Journals a failure. A settled state ignores it.
    pub(crate) fn fail(&self, failure: Failure) {
        self.send(Some(Event::FailureOccurred(failure)), |state| {
            if state.is_settled() { Err(()) } else { Ok(()) }
        });
    }

    /// One send: `change`, then `event` journaled, and the counters it changed to the sink in
    /// the same order. Nothing is sent if `change` returns `Err`, or nothing changed.
    fn send(&self, event: Option<Event<C::Status>>, change: impl FnOnce(&mut C) -> Result<(), ()>) {
        self.sender.send_if_modified(|(state, journal)| {
            let before = state.clone();
            if change(state).is_err() {
                return false;
            }
            if let Some(sink) = &self.sink {
                let delta = state.counts().since(before.counts());
                if delta != C::Counts::default() {
                    sink(&delta);
                }
            }
            journal.extend(event);
            event.is_some() || *state != before
        });
    }
}

/// Moves a cell to its final status when its last clone drops. Every task that can publish into
/// the cell holds a clone, so that move is always the last.
pub(crate) struct Guard<C: Component>(Arc<Settle<C>>);

pub(crate) struct Settle<C: Component> {
    cell: Arc<Cell<C>>,
    last: C::Status,
}

impl<C: Component> Drop for Settle<C> {
    fn drop(&mut self) {
        let settled = self.cell.transition(self.last, |_| {});
        debug_assert!(settled.is_ok(), "{settled:?}");
    }
}

impl<C: Component> Guard<C> {
    pub(crate) fn new(cell: Arc<Cell<C>>, last: C::Status) -> Self {
        Self(Arc::new(Settle { cell, last }))
    }

    pub(crate) fn downgrade(&self) -> WeakGuard<C> {
        WeakGuard(Arc::downgrade(&self.0))
    }
}

impl<C: Component> Clone for Guard<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C: Component> Deref for Guard<C> {
    type Target = Cell<C>;

    fn deref(&self) -> &Cell<C> {
        &self.0.cell
    }
}

/// A guard that does not keep its cell from settling.
pub(crate) struct WeakGuard<C: Component>(Weak<Settle<C>>);

impl<C: Component> WeakGuard<C> {
    /// A guard, unless the cell has settled.
    pub(crate) fn upgrade(&self) -> Option<Guard<C>> {
        self.0.upgrade().map(Guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ContractDaemon's statuses and table.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Daemon {
        Stopped,
        Running,
        Completed,
        Failed,
    }

    impl Status for Daemon {
        fn is_valid(self, to: Self) -> bool {
            matches!(
                (self, to),
                (Self::Stopped, Self::Running)
                    | (Self::Running, Self::Completed)
                    | (Self::Stopped | Self::Running, Self::Failed)
                    | (Self::Failed, Self::Completed)
            )
        }
    }

    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    struct Tally {
        seen: u64,
    }
    counts!(Tally { seen });

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Probe {
        status: Daemon,
        tally: Tally,
    }

    impl Contract for Probe {
        type Status = Daemon;

        fn status(&self) -> Daemon {
            self.status
        }

        fn set_status(&mut self, status: Daemon) {
            self.status = status;
        }

        fn is_settled(&self) -> bool {
            self.status == Daemon::Completed
        }
    }

    impl Component for Probe {
        type Counts = Tally;

        fn counts(&self) -> &Tally {
            &self.tally
        }
    }

    fn probe() -> Probe {
        Probe {
            status: Daemon::Stopped,
            tally: Tally::default(),
        }
    }

    #[tokio::test]
    async fn transitions_follow_the_table_and_waits_replay_the_journal() {
        let summed = Arc::new(std::sync::Mutex::new(Tally::default()));
        let into = summed.clone();
        let cell = Cell::new(
            probe(),
            Some(Arc::new(move |delta: &Tally| {
                into.lock().unwrap().add(delta)
            })),
        );
        let mut observed = cell.observe();
        let seen = |probe: &mut Probe| probe.tally.seen += 1;
        assert!(cell.transition(Daemon::Running, seen).unwrap());
        assert!(!cell.transition(Daemon::Running, seen).unwrap());
        cell.fail(Failure::DeadlineExceeded);
        assert!(cell.transition(Daemon::Failed, |_| {}).unwrap());
        // Running was held only briefly, but the journal holds it.
        assert_eq!(
            observed.wait_for(Daemon::Running).await.unwrap().status,
            Daemon::Failed
        );
        assert_eq!(
            observed.wait_for_failure().await,
            Ok(Failure::DeadlineExceeded)
        );
        assert_eq!(
            observed.now().tally.seen,
            1,
            "a no-op transition changes nothing"
        );
        assert_eq!(summed.lock().unwrap().seen, 1);
        assert_eq!(
            cell.transition(Daemon::Running, |_| {})
                .unwrap_err()
                .failure(),
            Failure::InvalidState,
            "cannot restart after failure"
        );

        assert!(cell.transition(Daemon::Completed, |_| {}).unwrap());
        cell.update(seen);
        assert_eq!(
            observed.settled().await.tally.seen,
            1,
            "a settled state never changes"
        );
        assert_eq!(
            observed.journal(),
            [
                Event::StatusChanged(Daemon::Stopped),
                Event::StatusChanged(Daemon::Running),
                Event::FailureOccurred(Failure::DeadlineExceeded),
                Event::StatusChanged(Daemon::Failed),
                Event::StatusChanged(Daemon::Completed),
            ]
        );
        let Unreachable(last) = observed
            .until(|probe| probe.tally.seen > 1)
            .await
            .unwrap_err();
        assert_eq!(last.status, Daemon::Completed);
    }

    #[tokio::test]
    async fn the_last_guard_settles_and_a_dropped_sender_is_unreachable() {
        let cell = Arc::new(Cell::new(probe(), None));
        let mut observed = cell.observe();
        cell.transition(Daemon::Running, |_| {}).unwrap();
        let guard = Guard::new(cell.clone(), Daemon::Completed);
        let weak = guard.downgrade();
        drop(guard);
        assert!(weak.upgrade().is_none());
        assert_eq!(observed.settled().await.status, Daemon::Completed);

        let cell = Cell::new(probe(), None);
        let mut observed = cell.observe();
        drop(cell);
        assert!(observed.wait_for(Daemon::Running).await.is_err());
        assert_eq!(observed.settled().await.status, Daemon::Stopped);
    }
}
