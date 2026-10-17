//! Coven's scrivener: an append-only journal whose entries have positions from 1, which tails
//! and waits follow in order. A bounded one drops its oldest entry when an append finds it
//! full; a tail that had not reached the dropped entries skips them, and the gap in positions
//! shows how many.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use tokio::sync::watch;

pub(crate) struct Scrivener<T> {
    capacity: usize,
    entries: Mutex<Entries<T>>,
    /// The position of the last entry written; 0 before the first.
    written: watch::Sender<u64>,
}

struct Entries<T> {
    /// The position of `entries[0]`.
    first: u64,
    entries: VecDeque<Arc<T>>,
}

impl<T> Scrivener<T> {
    /// A scrivener that keeps every entry.
    pub(crate) fn new() -> Self {
        Self::bounded(usize::MAX)
    }

    /// A scrivener that keeps at most `capacity` entries, dropping the oldest.
    pub(crate) fn bounded(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: Mutex::new(Entries {
                first: 1,
                entries: VecDeque::new(),
            }),
            written: watch::channel(0).0,
        }
    }

    /// Appends `entry`, and returns its position.
    pub(crate) fn write(&self, entry: T) -> u64 {
        let position = {
            let mut entries = self.entries.lock().expect("scrivener lock");
            if entries.entries.len() == self.capacity {
                entries.entries.pop_front();
                entries.first += 1;
            }
            entries.entries.push_back(Arc::new(entry));
            entries.first + entries.entries.len() as u64 - 1
        };
        self.written.send_replace(position);
        position
    }

    /// Follows the entries after position `after`, in order, as they are written.
    pub(crate) fn tail(self: &Arc<Self>, after: u64) -> Tail<T> {
        Tail {
            written: self.written.subscribe(),
            scrivener: self.clone(),
            after,
        }
    }

    /// The first entry after position `after` that `matches`, now or once it is written.
    pub(crate) async fn wait_for(
        self: &Arc<Self>,
        after: u64,
        matches: impl Fn(&T) -> bool,
    ) -> (u64, Arc<T>) {
        let mut tail = self.tail(after);
        loop {
            let (position, entry) = tail.next().await;
            if matches(&entry) {
                return (position, entry);
            }
        }
    }

    /// Every entry it holds, in order.
    pub(crate) fn read_all(&self) -> Vec<(u64, Arc<T>)> {
        let entries = self.entries.lock().expect("scrivener lock");
        (entries.first..)
            .zip(entries.entries.iter().cloned())
            .collect()
    }
}

/// The entries after a position, in order, as they are written.
pub(crate) struct Tail<T> {
    scrivener: Arc<Scrivener<T>>,
    written: watch::Receiver<u64>,
    /// The position of the last entry returned.
    after: u64,
}

impl<T> Tail<T> {
    /// The next entry and its position, now or once it is written. A position past the one
    /// after the last skips the entries a bounded scrivener dropped before they were reached.
    pub(crate) async fn next(&mut self) -> (u64, Arc<T>) {
        loop {
            {
                let entries = self.scrivener.entries.lock().expect("scrivener lock");
                let position = (self.after + 1).max(entries.first);
                if let Some(entry) = entries.entries.get((position - entries.first) as usize) {
                    self.after = position;
                    return (position, entry.clone());
                }
            }
            // The scrivener holds the sender, so it is never dropped first.
            let _ = self.written.changed().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_bounded_scrivener_drops_its_oldest_entry_and_tails_skip_it() {
        let scrivener = Arc::new(Scrivener::bounded(2));
        let mut tail = scrivener.tail(0);
        assert_eq!(scrivener.write(1), 1);
        scrivener.write(2);
        scrivener.write(3);
        // Position 1 was dropped before the tail reached it.
        assert_eq!(tail.next().await, (2, Arc::new(2)));
        assert_eq!(tail.next().await, (3, Arc::new(3)));
        assert_eq!(scrivener.read_all(), [(2, Arc::new(2)), (3, Arc::new(3))]);

        // A tail made late still starts at the earliest entry held.
        assert_eq!(scrivener.tail(0).next().await, (2, Arc::new(2)));

        // A tail that has caught up, and a wait, follow the next write.
        let writer = scrivener.clone();
        tokio::spawn(async move { writer.write(4) });
        assert_eq!(tail.next().await, (4, Arc::new(4)));
        assert_eq!(
            scrivener.wait_for(0, |entry| *entry > 3).await,
            (4, Arc::new(4))
        );
    }
}
