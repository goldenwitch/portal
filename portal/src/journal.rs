//! An append-only journal of bounded length: appending to a full journal drops its oldest
//! entry, and readers follow it in order without ever holding up an append.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use tokio::sync::watch;

pub struct Journal<T> {
    capacity: usize,
    entries: Mutex<Entries<T>>,
    appended: watch::Sender<u64>,
}

struct Entries<T> {
    /// The sequence number of `entries[0]`.
    first: u64,
    entries: VecDeque<Arc<T>>,
}

impl<T> Journal<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: Mutex::new(Entries {
                first: 0,
                entries: VecDeque::new(),
            }),
            appended: watch::channel(0).0,
        }
    }

    pub fn append(&self, entry: T) {
        let end = {
            let mut entries = self.entries.lock().expect("journal lock");
            if entries.entries.len() == self.capacity {
                entries.entries.pop_front();
                entries.first += 1;
            }
            entries.entries.push_back(Arc::new(entry));
            entries.first + entries.entries.len() as u64
        };
        self.appended.send_replace(end);
    }

    /// A reader that starts at the journal's next append.
    pub fn reader(self: &Arc<Self>) -> Reader<T> {
        let receiver = self.appended.subscribe();
        let next = *receiver.borrow();
        Reader {
            journal: self.clone(),
            receiver,
            next,
        }
    }
}

/// Follows a journal in append order, skipping entries dropped before it reached them.
pub struct Reader<T> {
    journal: Arc<Journal<T>>,
    receiver: watch::Receiver<u64>,
    next: u64,
}

impl<T> Reader<T> {
    pub async fn next(&mut self) -> Arc<T> {
        loop {
            {
                let entries = self.journal.entries.lock().expect("journal lock");
                self.next = self.next.max(entries.first);
                let index = (self.next - entries.first) as usize;
                if let Some(entry) = entries.entries.get(index) {
                    self.next += 1;
                    return entry.clone();
                }
            }
            // The journal holds the sender, so it is never dropped first.
            let _ = self.receiver.changed().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_full_journal_drops_its_oldest_entry_and_readers_skip_it() {
        let journal = Arc::new(Journal::new(2));
        let mut reader = journal.reader();
        journal.append(1);
        journal.append(2);
        journal.append(3);
        assert_eq!(*reader.next().await, 2);
        assert_eq!(*reader.next().await, 3);

        // A reader that has caught up waits for the next append.
        let appender = journal.clone();
        tokio::spawn(async move { appender.append(4) });
        assert_eq!(*reader.next().await, 4);
    }
}
