//! Awaitable component state. Each component keeps its state in one watch cell: a transition
//! writes every field it changes in one send, so no snapshot is ever torn, and a state that
//! settles never changes again.

use std::{
    error::Error as StdError,
    fmt,
    ops::Deref,
    sync::{Arc, Weak},
};

use tokio::sync::watch;

/// A state with a final form: once `is_settled` holds, no field changes again.
pub trait Settles {
    fn is_settled(&self) -> bool;
}

/// A component's state as its observers see it, now or once it reaches a condition.
pub struct Observed<T>(watch::Receiver<T>);

impl<T> Clone for Observed<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: fmt::Debug> fmt::Debug for Observed<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Observed")
            .field(&*self.0.borrow())
            .finish()
    }
}

impl<T: Clone + Settles> Observed<T> {
    pub(crate) fn new(receiver: watch::Receiver<T>) -> Self {
        Self(receiver)
    }

    /// The state now.
    pub fn now(&self) -> T {
        self.0.borrow().clone()
    }

    /// The first state, now or later, for which `reached` holds, or `Unreachable` with the
    /// state once it settles, or every publisher is gone, without `reached` having held.
    ///
    /// `reached` must stay true once it is true, must be pure, and must not lock or await: it
    /// runs under the cell's read lock.
    pub async fn until(
        &mut self,
        mut reached: impl FnMut(&T) -> bool,
    ) -> Result<T, Unreachable<T>> {
        let mut held = false;
        let waited = self
            .0
            .wait_for(|state| {
                held = reached(state);
                held || state.is_settled()
            })
            .await
            .map(|state| state.clone());
        match waited {
            Ok(state) if held => Ok(state),
            Ok(state) => Err(Unreachable(state)),
            Err(_) => Err(Unreachable(self.now())),
        }
    }

    /// The final state, or the last one if every publisher is gone first.
    pub async fn settled(&mut self) -> T {
        let settled = self
            .0
            .wait_for(T::is_settled)
            .await
            .map(|state| state.clone());
        settled.unwrap_or_else(|_| self.now())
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

/// A component's state: its counters, which a sink may sum elsewhere.
pub(crate) trait Component: Clone + Settles + Send + Sync + 'static {
    type Counts: Counts;
    fn counts(&self) -> &Self::Counts;
}

/// Applies a component's counter deltas to one field of another cell.
pub(crate) type Sink<C> = Arc<dyn Fn(&C) + Send + Sync>;

/// One component's state cell, and the sink its counter deltas also go to.
pub(crate) struct Cell<S: Component> {
    sender: watch::Sender<S>,
    sink: Option<Sink<S::Counts>>,
}

impl<S: Component> Cell<S> {
    pub(crate) fn new(initial: S, sink: Option<Sink<S::Counts>>) -> Self {
        Self {
            sender: watch::Sender::new(initial),
            sink,
        }
    }

    pub(crate) fn observe(&self) -> Observed<S> {
        Observed::new(self.sender.subscribe())
    }

    pub(crate) fn now(&self) -> S {
        self.sender.borrow().clone()
    }

    /// One transition: `change` in a single send, and the counters it moved to the sink in the
    /// same order. A settled state ignores it.
    pub(crate) fn update(&self, change: impl FnOnce(&mut S)) {
        self.sender.send_if_modified(|state| {
            if state.is_settled() {
                return false;
            }
            let before = *state.counts();
            change(state);
            if let Some(sink) = &self.sink {
                let delta = state.counts().since(&before);
                if delta != S::Counts::default() {
                    sink(&delta);
                }
            }
            true
        });
    }
}

/// Publishes a cell's terminal marker when its last clone drops. Every task that can publish
/// into the cell holds a clone, so the marker is always the last write.
pub(crate) struct Guard<S: Component>(Arc<Settle<S>>);

pub(crate) struct Settle<S: Component> {
    cell: Arc<Cell<S>>,
    settle: fn(&mut S),
}

impl<S: Component> Drop for Settle<S> {
    fn drop(&mut self) {
        self.cell.update(self.settle);
    }
}

impl<S: Component> Guard<S> {
    pub(crate) fn new(cell: Arc<Cell<S>>, settle: fn(&mut S)) -> Self {
        Self(Arc::new(Settle { cell, settle }))
    }

    pub(crate) fn downgrade(&self) -> WeakGuard<S> {
        WeakGuard(Arc::downgrade(&self.0))
    }
}

impl<S: Component> Clone for Guard<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<S: Component> Deref for Guard<S> {
    type Target = Cell<S>;

    fn deref(&self) -> &Cell<S> {
        &self.0.cell
    }
}

/// A guard that does not keep its cell from settling.
pub(crate) struct WeakGuard<S: Component>(Weak<Settle<S>>);

impl<S: Component> WeakGuard<S> {
    /// A guard, unless the cell has settled.
    pub(crate) fn upgrade(&self) -> Option<Guard<S>> {
        self.0.upgrade().map(Guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    struct Tally {
        seen: u64,
    }
    counts!(Tally { seen });

    #[derive(Debug, Default, Clone, PartialEq, Eq)]
    struct Probe {
        tally: Tally,
        done: bool,
    }

    impl Settles for Probe {
        fn is_settled(&self) -> bool {
            self.done
        }
    }

    impl Component for Probe {
        type Counts = Tally;
        fn counts(&self) -> &Tally {
            &self.tally
        }
    }

    #[tokio::test]
    async fn until_reaches_or_reports_a_settled_state() {
        let summed = Arc::new(std::sync::Mutex::new(Tally::default()));
        let into = summed.clone();
        let cell = Arc::new(Cell::new(
            Probe::default(),
            Some(Arc::new(move |delta: &Tally| {
                into.lock().unwrap().add(delta)
            })),
        ));
        let mut observed = cell.observe();
        let guard = Guard::new(cell.clone(), |probe| probe.done = true);
        guard.update(|probe| probe.tally.seen += 2);
        assert_eq!(
            observed
                .until(|probe| probe.tally.seen >= 2)
                .await
                .unwrap()
                .tally
                .seen,
            2
        );
        assert_eq!(summed.lock().unwrap().seen, 2);

        let weak = guard.downgrade();
        drop(guard);
        assert!(weak.upgrade().is_none());
        let Unreachable(last) = observed
            .until(|probe| probe.tally.seen >= 3)
            .await
            .unwrap_err();
        assert!(last.done);
        cell.update(|probe| probe.tally.seen += 1);
        assert_eq!(
            observed.settled().await.tally.seen,
            2,
            "a settled state never changes"
        );
    }

    #[tokio::test]
    async fn a_dropped_sender_is_unreachable() {
        let cell = Cell::new(Probe::default(), None);
        let mut observed = cell.observe();
        drop(cell);
        assert!(observed.until(|probe| probe.tally.seen > 0).await.is_err());
        assert!(!observed.settled().await.done);
    }
}
