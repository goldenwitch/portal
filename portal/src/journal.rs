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
        self.append_then(entry, || {});
    }

    /// Appends `entry`, then runs `appended` before any reader can reach the entry.
    pub fn append_then(&self, entry: T, appended: impl FnOnce()) {
        let end = {
            let mut entries = self.entries.lock().expect("journal lock");
            if entries.entries.len() == self.capacity {
                entries.entries.pop_front();
                entries.first += 1;
            }
            entries.entries.push_back(Arc::new(entry));
            appended();
            entries.first + entries.entries.len() as u64
        };
        self.appended.send_replace(end);
    }

    /// The entries the journal holds now, oldest first.
    pub fn snapshot(&self) -> Vec<Arc<T>> {
        let entries = self.entries.lock().expect("journal lock");
        entries.entries.iter().cloned().collect()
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
            if self.receiver.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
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
        assert_eq!(
            journal.snapshot().iter().map(|e| **e).collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(*reader.next().await, 2);
        assert_eq!(*reader.next().await, 3);

        let waiting = tokio::spawn(async move {
            let journal = Arc::new(Journal::new(4));
            let appender = journal.clone();
            let task = tokio::spawn(async move {
                tokio::task::yield_now().await;
                appender.append(7);
            });
            let value = *journal.reader().next().await;
            task.await.unwrap();
            value
        });
        assert_eq!(waiting.await.unwrap(), 7);
    }
}
