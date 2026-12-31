// SPDX-License-Identifier: BUSL-1.1
//! A session's streams (Step 12) as the application holds them. One book holds every stream's
//! two halves, shared by the application's handles and the pipe's task: a handle writes into its
//! half and reads from the peer's, and the pipe sends and receives them on whichever tunnels
//! carry the session.
//!
//! A side acknowledges the peer's bytes once its application has read them, so what a stream
//! holds unread never passes `stream_window_bytes`. A stream its application does not read
//! holds back only itself until the peer's unacknowledged bytes reach `session_window_bytes`,
//! which then holds back every stream of the peer's.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    future::poll_fn,
    io,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    task::{Context, Poll, Waker},
};

use bytes::{Buf, Bytes, BytesMut};
use portal_core::manifest::Session;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::Notify,
};

use crate::pipe::End;

/// Which side of the session opened a stream, as this side sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Opener {
    Local,
    Peer,
}

/// A stream's name in its session: who opened it, and its number among the streams that side
/// opened, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StreamId {
    pub opener: Opener,
    pub number: u64,
}

/// How a stream ended, as its application sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Each side acknowledged the other's `End`: every byte this side wrote reached the peer's
    /// application, which read it, and every byte of the peer's was read here.
    Finished,
    /// A `Reset` went each way, `code` the first, sent by the peer when `by_peer`.
    Reset { code: u64, by_peer: bool },
    /// The session ended, as `End` says, before the stream was done.
    Unfinished(End),
}

/// How a done stream ended, kept so a late request for it is answered with what ended it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Done {
    /// Each side acknowledged the other's `End`; the peer's half was this long.
    Finished { peer_total: u64 },
    /// A `Reset` went each way, `code` the first.
    Reset { code: u64, by_peer: bool },
}

/// One stream that is not yet done.
#[derive(Debug, Default)]
pub(crate) struct Buffer {
    /// This side's half from `acked` to `written`, kept until acknowledged.
    pub outbound: BytesMut,
    pub written: u64,
    pub acked: u64,
    /// The application ended this side's half.
    pub local_ended: bool,
    /// This side's `End` was sent on some request.
    pub end_sent: bool,
    pub end_acked: bool,
    /// The peer's half that arrived and the application has not read.
    pub inbound: VecDeque<Bytes>,
    pub received: u64,
    /// What the application has read, or what was discarded for it: what this side
    /// acknowledges.
    pub read: u64,
    pub peer_end: Option<u64>,
    /// The last `Ack` this side sent on any request.
    pub acknowledged: u64,
    pub acknowledged_end: bool,
    pub reset_sent: Option<u64>,
    pub reset_received: Option<u64>,
    /// The peer's `Reset` came before this side sent one: this side's is its answer.
    pub reset_by_peer: bool,
    /// The application let the stream go: whatever of the peer's half arrives counts as read.
    pub discard: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
    /// What it adds to the book's totals.
    tallied: Tally,
}

/// What a stream adds to its book's totals, kept so that no one goes through every stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tally {
    /// It counts against its opener's `stream_limit`.
    counted: bool,
    /// The application holds it: it has not let it go, and it is not being reset.
    held: bool,
    /// This side's half has not all arrived.
    undelivered: bool,
}

impl Buffer {
    /// Whether the peer's whole half has been read.
    pub fn read_all(&self) -> bool {
        self.peer_end == Some(self.read)
    }

    /// Whether the stream is done for this side (Step 12).
    pub fn is_done(&self) -> bool {
        (self.end_acked && self.acknowledged_end)
            || (self.reset_sent.is_some() && self.reset_received.is_some())
    }

    /// Whether this stream, not yet done, counts against its opener's `stream_limit`, as
    /// `opener` says this side counts it. The opener counts it until it is done, so a stream's
    /// requests never outnumber what the limit allows; the other side stops at what it sent.
    fn counts(&self, opener: Opener) -> bool {
        match opener {
            Opener::Local => true,
            Opener::Peer => self.reset_sent.is_none() && !(self.end_sent && self.acknowledged_end),
        }
    }

    /// Whether this side's half arrived: every byte and the end acknowledged, or the stream
    /// reset.
    fn delivered(&self) -> bool {
        self.end_acked || self.reset_sent.is_some() || self.reset_received.is_some()
    }

    fn tally(&self, opener: Opener) -> Tally {
        Tally {
            counted: self.counts(opener),
            held: !self.discard && self.reset_sent.is_none() && self.reset_received.is_none(),
            undelivered: !self.delivered(),
        }
    }

    fn wake(&mut self) {
        for waker in [self.reader.take(), self.writer.take()]
            .into_iter()
            .flatten()
        {
            waker.wake();
        }
    }
}

/// Every stream of one session.
pub(crate) struct Book {
    pub limits: Session,
    pub streams: BTreeMap<StreamId, Buffer>,
    /// The streams that changed since the pipe last went through them, and those a request came
    /// for: the only ones its next pass visits.
    pub due: BTreeSet<StreamId>,
    /// How many of `streams` each opener counts, by `Opener`.
    counted: [u64; 2],
    /// How many of `streams` the application holds.
    held: u64,
    /// How many of `streams` have a half of this side's that has not all arrived.
    undelivered: u64,
    /// Every done stream, for the session's life: it answers a late request, and it is each
    /// handle's `ending`. Compacting it would need a handle to keep its own `Ending`.
    pub done: HashMap<StreamId, Done>,
    /// Bytes this side holds unacknowledged across its streams.
    pub unacked: u64,
    /// Over the session's life: bytes the application wrote, bytes of those the peer
    /// acknowledged, and bytes of the peer's that arrived.
    pub written: u64,
    pub acked: u64,
    pub received: u64,
    /// The streams this side has opened.
    pub opened: u64,
    /// The streams the peer opened that arrived.
    pub arrived: u64,
    /// The highest number of a stream of the peer's that arrived.
    pub peer_highest: u64,
    /// Streams the peer opened that the application has not taken.
    incoming: VecDeque<StreamId>,
    /// The application closed the session: this side opens no more streams.
    pub closed: bool,
    /// How many streams the peer opened, once its `Finish` said so: it opens no more.
    pub peer_opened: Option<u64>,
    /// How the session ended, once it has.
    pub outcome: Option<End>,
    accepting: Waiters,
    opening: Waiters,
    /// The streams whose writer waits for room in `session_window_bytes`.
    windowed: BTreeMap<StreamId, Waker>,
    /// Handles waiting for their stream to be done, by the stream.
    ending: HashMap<StreamId, Waiters>,
}

/// Those that wait for one thing, each with one waker for as long as it waits.
#[derive(Default)]
struct Waiters {
    next: u64,
    wakers: BTreeMap<u64, Waker>,
}

impl Waiters {
    /// Waits, in `place` if it waited before.
    fn wait(&mut self, place: &mut Option<u64>, waker: &Waker) {
        let place = *place.get_or_insert_with(|| {
            self.next += 1;
            self.next
        });
        self.wakers.insert(place, waker.clone());
    }

    fn wake(&mut self) {
        for waker in std::mem::take(&mut self.wakers).into_values() {
            waker.wake();
        }
    }
}

/// A place among `Waiters` of the book, given up as the future that waits is dropped.
struct Place<F: Fn(&mut Book) -> Option<&mut Waiters>> {
    streams: Arc<Streams>,
    waiters: F,
    place: Option<u64>,
}

impl<F: Fn(&mut Book) -> Option<&mut Waiters>> Place<F> {
    fn new(streams: Arc<Streams>, waiters: F) -> Self {
        Self {
            streams,
            waiters,
            place: None,
        }
    }

    fn wait(&mut self, book: &mut Book, waker: &Waker) {
        if let Some(waiters) = (self.waiters)(book) {
            waiters.wait(&mut self.place, waker);
        }
    }
}

impl<F: Fn(&mut Book) -> Option<&mut Waiters>> Drop for Place<F> {
    fn drop(&mut self) {
        if let Some(place) = self.place
            && let Some(waiters) = (self.waiters)(&mut self.streams.lock())
        {
            waiters.wakers.remove(&place);
        }
    }
}

impl Book {
    fn new(limits: Session) -> Self {
        Self {
            limits,
            streams: BTreeMap::new(),
            due: BTreeSet::new(),
            counted: [0; 2],
            held: 0,
            undelivered: 0,
            done: HashMap::new(),
            unacked: 0,
            written: 0,
            acked: 0,
            received: 0,
            opened: 0,
            arrived: 0,
            peer_highest: 0,
            incoming: VecDeque::new(),
            closed: false,
            peer_opened: None,
            outcome: None,
            accepting: Waiters::default(),
            opening: Waiters::default(),
            windowed: BTreeMap::new(),
            ending: HashMap::new(),
        }
    }

    /// How many streams opened by `opener` this side counts against `stream_limit`, as of the
    /// pipe's last pass over what changed.
    pub fn counted(&self, opener: Opener) -> u64 {
        self.counted[opener as usize]
    }

    fn begin(&mut self, id: StreamId, buffer: Buffer) {
        self.streams.insert(id, buffer);
        self.tally(id);
        self.due.insert(id);
    }

    /// The buffer of a stream that is to be changed.
    pub fn change(&mut self, id: StreamId) -> Option<&mut Buffer> {
        let buffer = self.streams.get_mut(&id)?;
        self.due.insert(id);
        Some(buffer)
    }

    /// Brings the totals up to date with a stream.
    fn tally(&mut self, id: StreamId) {
        if let Some(buffer) = self.streams.get_mut(&id) {
            let now = buffer.tally(id.opener);
            let before = std::mem::replace(&mut buffer.tallied, now);
            self.count(id.opener, before, now);
        }
    }

    fn count(&mut self, opener: Opener, before: Tally, now: Tally) {
        for (total, before, now) in [
            (
                &mut self.counted[opener as usize],
                before.counted,
                now.counted,
            ),
            (&mut self.held, before.held, now.held),
            (&mut self.undelivered, before.undelivered, now.undelivered),
        ] {
            *total = *total + u64::from(now) - u64::from(before);
        }
    }

    /// Takes in a stream the peer opened, if the session's limits allow it.
    pub fn arrive(&mut self, number: u64) -> bool {
        if number == 0
            || number > self.limits.stream_total
            || self.peer_opened.is_some_and(|opened| number > opened)
            || self.counted(Opener::Peer) >= self.limits.stream_limit
        {
            return false;
        }
        let id = StreamId {
            opener: Opener::Peer,
            number,
        };
        let mut buffer = Buffer::default();
        if self.closed {
            // No one will take it: it is reset at once.
            buffer.reset_sent = Some(0);
        } else {
            self.incoming.push_back(id);
            self.accepting.wake();
        }
        self.begin(id, buffer);
        self.arrived += 1;
        self.peer_highest = self.peer_highest.max(number);
        true
    }

    /// Moves each of `changed` that is done out of `streams`, wakes whoever waits on it, and
    /// returns them.
    pub fn settle(&mut self, changed: &BTreeSet<StreamId>) -> BTreeSet<StreamId> {
        let mut done = BTreeSet::new();
        for &id in changed {
            self.tally(id);
            if self.streams.get(&id).is_some_and(Buffer::is_done) {
                done.insert(id);
            }
        }
        for &id in &done {
            let mut buffer = self.streams.remove(&id).expect("a stream just listed");
            buffer.wake();
            let ended = match (buffer.reset_received, buffer.reset_sent) {
                (Some(code), Some(_)) if buffer.reset_by_peer => Done::Reset {
                    code,
                    by_peer: true,
                },
                (_, Some(code)) => Done::Reset {
                    code,
                    by_peer: false,
                },
                _ => Done::Finished {
                    peer_total: buffer.read,
                },
            };
            self.count(id.opener, buffer.tallied, Tally::default());
            self.unacked -= buffer.outbound.len() as u64;
            self.done.insert(id, ended);
            self.ending.remove(&id).unwrap_or_default().wake();
        }
        if !done.is_empty() {
            self.opening.wake();
            self.wake_windowed();
        }
        if self.closed || self.outcome.is_some() || self.no_more_arrive() {
            self.accepting.wake();
        }
        #[cfg(test)]
        self.check();
        done
    }

    /// The totals are those that going through every stream gives, but for one that changed since.
    #[cfg(test)]
    fn check(&self) {
        let (mut counted, mut held, mut undelivered) = ([0; 2], 0, 0);
        for (id, buffer) in &self.streams {
            assert!(
                self.due.contains(id) || buffer.tallied == buffer.tally(id.opener),
                "{id:?} changed, and is not due: {buffer:?}"
            );
            counted[id.opener as usize] += u64::from(buffer.tallied.counted);
            held += u64::from(buffer.tallied.held);
            undelivered += u64::from(buffer.tallied.undelivered);
        }
        assert_eq!(
            (counted, held, undelivered),
            (self.counted, self.held, self.undelivered)
        );
    }

    /// The peer's `Finish` arrived, saying it opened `opened` streams.
    pub fn finish_heard(&mut self, opened: u64) {
        self.peer_opened = Some(opened);
        self.accepting.wake();
    }

    /// Whether every stream the peer will open has arrived.
    fn no_more_arrive(&self) -> bool {
        self.peer_opened == Some(self.arrived)
    }

    /// Whether the application holds a stream that is not done: one it has not let go, and
    /// that is not being reset.
    pub fn held(&self) -> bool {
        self.held > 0
    }

    /// Whether every byte this side wrote, and every end, arrived.
    pub fn delivered(&self) -> bool {
        self.undelivered == 0
    }

    /// Drops this side's half of a stream, as a `Reset` does.
    pub fn drop_halves(&mut self, id: StreamId) {
        if let Some(buffer) = self.streams.get_mut(&id) {
            self.due.insert(id);
            self.unacked -= buffer.outbound.len() as u64;
            buffer.acked = buffer.written;
            buffer.outbound.clear();
            buffer.inbound.clear();
            buffer.wake();
        }
        self.wake_windowed();
    }

    /// Records how the session ended, and wakes every handle so it sees it.
    pub fn end(&mut self, outcome: End) {
        self.outcome = Some(outcome);
        for buffer in self.streams.values_mut() {
            buffer.wake();
        }
        self.accepting.wake();
        self.opening.wake();
        self.wake_windowed();
        for (_, mut waiting) in self.ending.drain() {
            waiting.wake();
        }
    }

    /// How many wait for anything in the book.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        let ending = self.ending.values().map(|waiting| waiting.wakers.len());
        self.accepting.wakers.len()
            + self.opening.wakers.len()
            + self.windowed.len()
            + ending.sum::<usize>()
    }

    /// There may be room in the session's window.
    fn wake_windowed(&mut self) {
        for writer in std::mem::take(&mut self.windowed).into_values() {
            writer.wake();
        }
    }

    /// How `id` ended, once it has: done, or not done when the session ended.
    fn ending(&self, id: StreamId) -> Option<Ending> {
        match self.done.get(&id) {
            Some(Done::Finished { .. }) => Some(Ending::Finished),
            Some(Done::Reset { code, by_peer }) => Some(Ending::Reset {
                code: *code,
                by_peer: *by_peer,
            }),
            None => self.outcome.map(Ending::Unfinished),
        }
    }

    /// Wakes the stream's reader, once bytes or the end of the peer's half arrived.
    pub fn arrived_for(&mut self, id: StreamId) {
        if let Some(reader) = self
            .streams
            .get_mut(&id)
            .and_then(|buffer| buffer.reader.take())
        {
            reader.wake();
        }
    }

    /// Wakes the stream's writer and every writer waiting for the session's window.
    pub fn acked_for(&mut self, id: StreamId) {
        if let Some(writer) = self
            .streams
            .get_mut(&id)
            .and_then(|buffer| buffer.writer.take())
        {
            writer.wake();
        }
        self.wake_windowed();
    }
}

/// The book, and how the application tells the pipe it changed.
pub(crate) struct Streams {
    book: Mutex<Book>,
    pub notify: Notify,
}

impl Streams {
    pub fn new(limits: Session) -> Arc<Self> {
        Arc::new(Self {
            book: Mutex::new(Book::new(limits)),
            notify: Notify::new(),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, Book> {
        self.book.lock().expect("stream book lock")
    }

    /// Opens a stream, once this side holds fewer than `stream_limit` of its own.
    pub async fn open(self: &Arc<Self>) -> io::Result<PortalStream> {
        let mut place = Place::new(self.clone(), |book| Some(&mut book.opening));
        let id = poll_fn(|context| {
            let mut book = self.lock();
            if let Some(outcome) = book.outcome {
                return Poll::Ready(Err(ended(outcome)));
            }
            if book.closed {
                return Poll::Ready(Err(not_connected()));
            }
            if book.opened >= book.limits.stream_total {
                return Poll::Ready(Err(io::Error::other(
                    "the session has opened stream_total streams",
                )));
            }
            if book.counted(Opener::Local) >= book.limits.stream_limit {
                place.wait(&mut book, context.waker());
                return Poll::Pending;
            }
            book.opened += 1;
            let id = StreamId {
                opener: Opener::Local,
                number: book.opened,
            };
            book.begin(id, Buffer::default());
            Poll::Ready(Ok(id))
        })
        .await?;
        self.notify.notify_one();
        Ok(PortalStream {
            id,
            streams: self.clone(),
            released: false,
        })
    }

    /// The next stream the peer opened, or `None` once no more can come: the session is closed
    /// or has ended, or the peer's `Finish` said it opens no more and every one it opened has
    /// been taken.
    pub async fn accept(self: &Arc<Self>) -> Option<PortalStream> {
        let mut place = Place::new(self.clone(), |book| Some(&mut book.accepting));
        let id = poll_fn(|context| {
            let mut book = self.lock();
            if let Some(id) = book.incoming.pop_front() {
                return Poll::Ready(Some(id));
            }
            if book.closed || book.outcome.is_some() || book.no_more_arrive() {
                return Poll::Ready(None);
            }
            place.wait(&mut book, context.waker());
            Poll::Pending
        })
        .await?;
        Some(PortalStream {
            id,
            streams: self.clone(),
            released: false,
        })
    }

    /// The application closed the session: it opens no more streams, and the peer's streams it
    /// has not taken are reset.
    pub fn close(&self) {
        let mut book = self.lock();
        book.closed = true;
        let untaken: Vec<StreamId> = book.incoming.drain(..).collect();
        for id in untaken {
            if let Some(buffer) = book.change(id) {
                buffer.reset_sent.get_or_insert(0);
            }
            book.drop_halves(id);
        }
        book.accepting.wake();
        book.opening.wake();
        drop(book);
        self.notify.notify_one();
    }
}

fn not_connected() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the session was closed")
}

fn ended(outcome: End) -> io::Error {
    match outcome {
        End::Broken => io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "the session broke: its peer was lost",
        ),
        _ => io::Error::new(io::ErrorKind::NotConnected, "the session ended"),
    }
}

fn reset(code: u64, by_peer: bool) -> io::Error {
    let who = if by_peer { "the peer" } else { "this side" };
    io::Error::new(
        io::ErrorKind::ConnectionReset,
        format!("the stream was reset by {who} with code {code}"),
    )
}

/// One stream of a session: an ordered, reliable byte stream each way, independent of the
/// session's other streams. Reads take the peer's bytes; writes wait once `stream_window_bytes`
/// are unacknowledged on the stream, or `session_window_bytes` across the session.
/// `shutdown` ends this side's half; dropping the stream ends it too, and discards whatever of
/// the peer's half still arrives.
pub struct PortalStream {
    id: StreamId,
    streams: Arc<Streams>,
    released: bool,
}

impl PortalStream {
    pub fn id(&self) -> StreamId {
        self.id
    }

    pub fn opener(&self) -> Opener {
        self.id.opener
    }

    /// Its number among the streams its opener opened, counted from 1.
    pub fn number(&self) -> u64 {
        self.id.number
    }

    /// Ends the stream at once, both ways, telling the peer `code`. Bytes not yet acknowledged
    /// either way are dropped. It changes nothing on a stream already done.
    pub fn reset(&self, code: u64) {
        let mut book = self.streams.lock();
        let Some(buffer) = book.streams.get_mut(&self.id) else {
            return;
        };
        if buffer.reset_sent.is_some() {
            return;
        }
        buffer.reset_sent = Some(code);
        book.drop_halves(self.id);
        drop(book);
        self.streams.notify.notify_one();
    }

    /// The code the peer reset the stream with, if it did.
    pub fn reset_by_peer(&self) -> Option<u64> {
        let book = self.streams.lock();
        match book.done.get(&self.id) {
            Some(Done::Reset {
                code,
                by_peer: true,
            }) => Some(*code),
            _ => book
                .streams
                .get(&self.id)
                .filter(|buffer| buffer.reset_by_peer)
                .and_then(|buffer| buffer.reset_received),
        }
    }

    /// How the stream ended, once it has, without waiting.
    pub fn ending(&self) -> Option<Ending> {
        self.streams.lock().ending(self.id)
    }

    /// Resolves once the stream is done for this side (Step 12), or the session ended first.
    /// A stream is done only once this side has read the peer's whole half, so a caller that
    /// waits without reading waits until the session ends; `close` lets the stream go and
    /// waits in one call.
    pub fn done(&self) -> impl Future<Output = Ending> + Send + 'static {
        until_done(self.streams.clone(), self.id)
    }

    /// Ends this side's half and lets the stream go, as dropping it does, discarding whatever
    /// of the peer's half still arrives. The future it returns resolves as `done` does; it can
    /// be dropped unawaited.
    pub fn close(mut self) -> impl Future<Output = Ending> + Send + 'static {
        self.release();
        until_done(self.streams.clone(), self.id)
    }

    fn release(&mut self) {
        if std::mem::replace(&mut self.released, true) {
            return;
        }
        let mut book = self.streams.lock();
        if let Some(buffer) = book.change(self.id) {
            buffer.local_ended = true;
            buffer.discard = true;
            buffer.read = buffer.received;
            buffer.inbound.clear();
        }
        drop(book);
        self.streams.notify.notify_one();
    }

    /// The error a done or reset stream gives, or that the session's end gives.
    fn finished(book: &Book, id: StreamId) -> Option<io::Error> {
        if let Some(Done::Reset { code, by_peer }) = book.done.get(&id) {
            return Some(reset(*code, *by_peer));
        }
        let buffer = book.streams.get(&id)?;
        match (buffer.reset_received, buffer.reset_sent) {
            (Some(code), _) if buffer.reset_by_peer || buffer.reset_sent.is_none() => {
                Some(reset(code, true))
            }
            (_, Some(code)) => Some(reset(code, false)),
            _ => None,
        }
    }
}

/// Resolves with how `id` ended, once it has.
pub(crate) fn until_done(streams: Arc<Streams>, id: StreamId) -> impl Future<Output = Ending> {
    let mut place = Place::new(streams.clone(), move |book| book.ending.get_mut(&id));
    poll_fn(move |context| {
        let mut book = streams.lock();
        match book.ending(id) {
            Some(ending) => Poll::Ready(ending),
            None => {
                book.ending.entry(id).or_default();
                place.wait(&mut book, context.waker());
                Poll::Pending
            }
        }
    })
}

impl std::fmt::Debug for PortalStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PortalStream")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for PortalStream {
    fn drop(&mut self) {
        self.release();
    }
}

impl AsyncRead for PortalStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.released {
            return Poll::Ready(Err(not_connected()));
        }
        let mut book = this.streams.lock();
        if let Some(error) = PortalStream::finished(&book, this.id) {
            return Poll::Ready(Err(error));
        }
        let outcome = book.outcome;
        let window = book.limits.stream_window_bytes;
        let Some(buffer) = book.streams.get_mut(&this.id) else {
            // Done, and not by a reset: every byte was read, and the end.
            return Poll::Ready(Ok(()));
        };
        if out.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let before = buffer.read;
        while out.remaining() > 0 {
            let Some(chunk) = buffer.inbound.front_mut() else {
                break;
            };
            let take = chunk.len().min(out.remaining());
            out.put_slice(&chunk[..take]);
            chunk.advance(take);
            buffer.read += take as u64;
            if chunk.is_empty() {
                buffer.inbound.pop_front();
            }
        }
        if buffer.read > before {
            // The pipe acknowledges what was read once the stream is drained, or once a quarter
            // of its window is: often enough that the peer never waits on it.
            let due = buffer.inbound.is_empty()
                || buffer.read - buffer.acknowledged >= (window / 4).max(1);
            book.due.insert(this.id);
            drop(book);
            if due {
                this.streams.notify.notify_one();
            }
            return Poll::Ready(Ok(()));
        }
        if buffer.read_all() {
            return Poll::Ready(Ok(()));
        }
        if let Some(outcome) = outcome {
            return Poll::Ready(Err(ended(outcome)));
        }
        buffer.reader = Some(context.waker().clone());
        Poll::Pending
    }
}

impl AsyncWrite for PortalStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if this.released {
            return Poll::Ready(Err(not_connected()));
        }
        let mut book = this.streams.lock();
        if let Some(error) = PortalStream::finished(&book, this.id) {
            return Poll::Ready(Err(error));
        }
        if let Some(outcome) = book.outcome {
            return Poll::Ready(Err(ended(outcome)));
        }
        let limits = book.limits;
        let unacked = book.unacked;
        let Some(buffer) = book.streams.get_mut(&this.id) else {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the stream is done",
            )));
        };
        if buffer.local_ended {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "this side of the stream has ended",
            )));
        }
        if bytes.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let stream_room = limits
            .stream_window_bytes
            .saturating_sub(buffer.outbound.len() as u64);
        let session_room = limits.session_window_bytes.saturating_sub(unacked);
        let room = stream_room.min(session_room).min(bytes.len() as u64) as usize;
        if room == 0 {
            if stream_room == 0 {
                buffer.writer = Some(context.waker().clone());
            } else {
                book.windowed.insert(this.id, context.waker().clone());
            }
            return Poll::Pending;
        }
        buffer.outbound.extend_from_slice(&bytes[..room]);
        buffer.written += room as u64;
        book.due.insert(this.id);
        book.unacked += room as u64;
        book.written += room as u64;
        drop(book);
        this.streams.notify.notify_one();
        Poll::Ready(Ok(room))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    /// Ends this side's half: the peer reads its end once it has every byte before it.
    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.released {
            return Poll::Ready(Err(not_connected()));
        }
        let mut book = this.streams.lock();
        if let Some(error) = PortalStream::finished(&book, this.id) {
            return Poll::Ready(Err(error));
        }
        if let Some(buffer) = book.change(this.id) {
            buffer.local_ended = true;
            // A write that waits fails now.
            buffer.wake();
        }
        if let Some(writer) = book.windowed.remove(&this.id) {
            writer.wake();
        }
        drop(book);
        this.streams.notify.notify_one();
        Poll::Ready(Ok(()))
    }
}
