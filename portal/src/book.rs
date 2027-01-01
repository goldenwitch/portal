// SPDX-License-Identifier: BUSL-1.1
//! The book of a session's streams (Step 12): each stream that isn't done, what a side counts over
//! all of them, and who waits.
//!
//! Where a stream is, is one value, [`Stream`], which holds what there is at that point and
//! nothing else. A stream changes in one way, [`Book::update`], which works out what follows from
//! what the stream is before and after: the totals, whom to wake, and whether it is done. So none
//! of that can be forgotten. `design/what-a-pass-visits.md` has the picture.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::Arc,
    task::Waker,
};

use bytes::{Buf, Bytes, BytesMut};
use portal_core::manifest::Session;
use tokio::io::ReadBuf;

use crate::{
    pipe::End,
    stream::{Ending, Opener, StreamId, Streams},
};

/// How a done stream ended, kept so a late request for it is answered with what ended it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Done {
    /// Each side acknowledged the other's `End`; the peer's half was this long.
    Finished { peer_total: u64 },
    /// A `Reset` went each way, `code` the first.
    Reset { code: u64, by_peer: bool },
}

/// Where a stream is on this side.
#[derive(Debug)]
pub(crate) enum Stream {
    /// Neither side reset it, and an end has yet to be acknowledged.
    Live(Live),
    /// This side reset it with `code`, and the peer has yet to answer. Where it had `ended` both
    /// ways and only the peer's acknowledgement was left, that answers it too: the peer is done
    /// as it sends that, and never hears of the reset.
    Reset { code: u64, ended: bool },
    /// It is done, and a pass moves it out of the book.
    Done(Done),
}

/// The two halves of a live stream.
#[derive(Debug, Default)]
pub(crate) struct Live {
    ours: Ours,
    theirs: Theirs,
}

/// This side's half.
#[derive(Debug, Default)]
struct Ours {
    /// What the peer has yet to acknowledge, from `acked` on.
    unacked: BytesMut,
    acked: u64,
    end: OurEnd,
}

/// How far the end of this side's half is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OurEnd {
    /// The application may write more.
    #[default]
    Open,
    /// The application ended it.
    Ended,
    /// `End` was sent on some request.
    Sent,
    /// The peer has the whole half.
    Acked,
}

/// The peer's half.
#[derive(Debug)]
struct Theirs {
    /// What arrived and the application has not read. `None` once the application let the stream
    /// go: whatever arrives counts as read.
    unread: Option<VecDeque<Bytes>>,
    received: u64,
    read: u64,
    /// The most that this side acknowledged on any request.
    acknowledged: u64,
    end: TheirEnd,
}

/// How far the end of the peer's half is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum TheirEnd {
    #[default]
    Unknown,
    /// `End` said how long it is.
    At(u64),
    /// This side acknowledged on some request that it read the whole half, which is this long.
    Acknowledged(u64),
}

impl TheirEnd {
    fn total(self) -> Option<u64> {
        match self {
            Self::Unknown => None,
            Self::At(total) | Self::Acknowledged(total) => Some(total),
        }
    }
}

impl Default for Theirs {
    fn default() -> Self {
        Self {
            unread: Some(VecDeque::new()),
            received: 0,
            read: 0,
            acknowledged: 0,
            end: TheirEnd::Unknown,
        }
    }
}

/// The peer sent what the stream does not allow.
#[derive(Debug)]
pub(crate) struct Broken;

impl Live {
    /// Bytes of the peer's half arrived, some of which may have been sent before.
    pub fn data(&mut self, offset: u64, bytes: &Bytes, window: u64) -> Result<(), Broken> {
        let theirs = &mut self.theirs;
        let length = bytes.len() as u64;
        if offset > theirs.received
            || theirs
                .end
                .total()
                .is_some_and(|total| offset + length > total)
            || offset + length > theirs.acknowledged.saturating_add(window)
        {
            return Err(Broken);
        }
        let known = theirs.received - offset;
        if known >= length {
            return Ok(());
        }
        theirs.received += length - known;
        match &mut theirs.unread {
            Some(unread) => unread.push_back(bytes.slice(known as usize..)),
            None => theirs.read = theirs.received,
        }
        Ok(())
    }

    /// The peer said how long its half is.
    pub fn end(&mut self, total: u64) -> Result<(), Broken> {
        let theirs = &mut self.theirs;
        match theirs.end.total() {
            None if total >= theirs.received => theirs.end = TheirEnd::At(total),
            Some(said) if said == total => {}
            _ => return Err(Broken),
        }
        Ok(())
    }

    /// The peer acknowledged this side's half up to `received`, and its end if `ended`, which it
    /// has only heard of if this side sent it.
    pub fn ack(&mut self, received: u64, ended: bool) -> Result<(), Broken> {
        let written = self.written();
        let whole = self.ours.end >= OurEnd::Sent && received == written;
        if received > written || (ended && !whole) {
            return Err(Broken);
        }
        let ours = &mut self.ours;
        if received > ours.acked {
            ours.unacked.advance((received - ours.acked) as usize);
            ours.acked = received;
        }
        if ended {
            ours.end = OurEnd::Acked;
        }
        Ok(())
    }

    /// The application writes. It has room for these. Whether it may: not once it ended this half.
    pub fn write(&mut self, bytes: &[u8]) -> bool {
        let open = self.ours.end == OurEnd::Open;
        if open {
            self.ours.unacked.extend_from_slice(bytes);
        }
        open
    }

    /// The application ends this side's half.
    pub fn finish(&mut self) {
        self.ours.end = self.ours.end.max(OurEnd::Ended);
    }

    /// The application lets the stream go, which ends this side's half and discards the peer's.
    pub fn let_go(&mut self) {
        self.finish();
        self.theirs.unread = None;
        self.theirs.read = self.theirs.received;
    }

    /// The application reads what fits.
    pub fn read(&mut self, out: &mut ReadBuf<'_>) {
        let Some(unread) = &mut self.theirs.unread else {
            return;
        };
        while out.remaining() > 0
            && let Some(chunk) = unread.front_mut()
        {
            let take = chunk.len().min(out.remaining());
            out.put_slice(&chunk[..take]);
            chunk.advance(take);
            self.theirs.read += take as u64;
            if chunk.is_empty() {
                unread.pop_front();
            }
        }
    }

    /// What this side has to acknowledge: how much was read, and whether that is all.
    pub fn to_say(&self) -> (u64, bool) {
        let theirs = &self.theirs;
        (theirs.read, theirs.end.total() == Some(theirs.read))
    }

    /// A request carried this.
    fn sent(&mut self, sent: Sent) {
        if let Some((read, whole)) = sent.acknowledged {
            self.theirs.acknowledged = self.theirs.acknowledged.max(read);
            if whole {
                self.theirs.end = TheirEnd::Acknowledged(read);
            }
        }
        if sent.end {
            self.ours.end = self.ours.end.max(OurEnd::Sent);
        }
    }

    /// How much was read that this side has yet to acknowledge on any request.
    pub fn unsaid(&self) -> u64 {
        self.theirs.read - self.theirs.acknowledged
    }

    pub fn has_unread(&self) -> bool {
        self.theirs.received > self.theirs.read
    }

    /// Whether the application ended this side's half.
    pub fn ended(&self) -> bool {
        self.ours.end >= OurEnd::Ended
    }

    /// What this side wrote that the peer has yet to acknowledge, and where that begins.
    pub fn unacked(&self) -> (u64, &[u8]) {
        (self.ours.acked, &self.ours.unacked)
    }

    /// How much the application wrote.
    pub fn written(&self) -> u64 {
        self.ours.acked + self.ours.unacked.len() as u64
    }

    /// Whether this side acknowledged the peer's end.
    fn acknowledged_end(&self) -> bool {
        matches!(self.theirs.end, TheirEnd::Acknowledged(_))
    }

    /// Whether each side acknowledged the other's end.
    fn is_done(&self) -> bool {
        self.ours.end == OurEnd::Acked && self.acknowledged_end()
    }
}

/// What a pass sent of a stream on one request, beside bytes.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Sent {
    /// An `Ack`: how much was read, and whether that is all.
    pub acknowledged: Option<(u64, bool)>,
    /// `End`.
    pub end: bool,
}

/// What a side counts over its streams.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Totals {
    /// How many count against each opener's `stream_limit`, by `Opener`.
    counted: [u64; 2],
    /// How many the application holds: it has not let them go, and they are not being reset.
    held: u64,
    /// How many have a half of this side's that has not all arrived.
    undelivered: u64,
    /// This side's bytes that are unacknowledged.
    unacked: u64,
}

impl Totals {
    fn each<const N: usize>(self, other: [Self; N], sum: impl Fn(u64, [u64; N]) -> u64) -> Self {
        let of = |total: fn(&Self) -> u64| sum(total(&self), other.each_ref().map(total));
        Self {
            counted: [of(|t| t.counted[0]), of(|t| t.counted[1])],
            held: of(|t| t.held),
            undelivered: of(|t| t.undelivered),
            unacked: of(|t| t.unacked),
        }
    }
}

impl Stream {
    fn live(&self) -> Option<&Live> {
        match self {
            Self::Live(live) => Some(live),
            Self::Reset { .. } | Self::Done(_) => None,
        }
    }

    /// What it adds to the totals. Its opener counts it until it is done, so a stream's requests
    /// never outnumber what the limit allows. The other side counts it until it resets it, or has
    /// sent its end and acknowledged the opener's.
    fn totals(&self, opener: Opener) -> Totals {
        let live = self.live();
        let counts = match opener {
            Opener::Local => true,
            Opener::Peer => {
                live.is_some_and(|live| live.ours.end < OurEnd::Sent || !live.acknowledged_end())
            }
        };
        let mut counted = [0; 2];
        counted[opener as usize] = u64::from(counts);
        let when = |is: fn(&Live) -> bool| u64::from(live.is_some_and(is));
        Totals {
            counted,
            held: when(|live| live.theirs.unread.is_some()),
            undelivered: when(|live| live.ours.end != OurEnd::Acked),
            unacked: live.map_or(0, |live| live.ours.unacked.len() as u64),
        }
    }

    /// What its reader waits for a change in.
    fn readable(&self) -> Option<(u64, Option<u64>)> {
        let theirs = &self.live()?.theirs;
        Some((theirs.received, theirs.end.total()))
    }

    /// What its writer waits for a change in.
    fn writable(&self) -> Option<(u64, bool)> {
        let live = self.live()?;
        Some((live.ours.acked, live.ended()))
    }
}

/// A stream in the book, and who waits for it.
struct Entry {
    stream: Stream,
    reader: Option<Waker>,
    writer: Option<Waker>,
    /// The place among [`Book::windowed`] of a writer that waited there and has not written since.
    windowed: Option<u64>,
    /// Handles that wait for it to be done.
    ending: Waiters,
}

/// Every stream of one session.
pub(crate) struct Book {
    pub limits: Session,
    streams: BTreeMap<StreamId, Entry>,
    /// The streams that changed since the pipe last went through them, and those a request came
    /// for, which its next pass visits.
    due: BTreeSet<StreamId>,
    /// Of `streams`.
    totals: Totals,
    /// Every done stream, for the session's life: it answers a late request, and it is each
    /// handle's `ending`. Compacting it would need a handle to keep its own `Ending`.
    done: HashMap<StreamId, Done>,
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
    closed: bool,
    /// How many streams the peer opened, once its `Finish` said so: it opens no more.
    peer_opened: Option<u64>,
    /// How the session ended, once it has.
    outcome: Option<End>,
    pub accepting: Waiters,
    pub opening: Waiters,
    /// The writers that wait for room in `session_window_bytes`, in the order that they came.
    windowed: Waiters,
}

/// Those that wait for one thing, each with one waker for as long as it waits. They are woken in
/// the order that they came.
#[derive(Default)]
pub(crate) struct Waiters {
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
pub(crate) struct Place<F: Fn(&mut Book) -> Option<&mut Waiters>> {
    streams: Arc<Streams>,
    waiters: F,
    place: Option<u64>,
}

impl<F: Fn(&mut Book) -> Option<&mut Waiters>> Place<F> {
    pub fn new(streams: Arc<Streams>, waiters: F) -> Self {
        Self {
            streams,
            waiters,
            place: None,
        }
    }

    pub fn wait(&mut self, book: &mut Book, waker: &Waker) {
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
    pub fn new(limits: Session) -> Self {
        Self {
            limits,
            streams: BTreeMap::new(),
            due: BTreeSet::new(),
            totals: Totals::default(),
            done: HashMap::new(),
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
            windowed: Waiters::default(),
        }
    }

    /// A stream that has not been moved out as done.
    pub fn stream(&self, id: StreamId) -> Option<&Stream> {
        self.streams.get(&id).map(|entry| &entry.stream)
    }

    pub fn live(&self, id: StreamId) -> Option<&Live> {
        self.stream(id)?.live()
    }

    /// How a stream that was moved out ended.
    pub fn done(&self, id: StreamId) -> Option<Done> {
        self.done.get(&id).copied()
    }

    pub fn done_total(&self) -> u64 {
        self.done.len() as u64
    }

    /// Whether the application closed the session.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// How many streams the peer opened, once its `Finish` said so.
    pub fn peer_opened(&self) -> Option<u64> {
        self.peer_opened
    }

    /// How the session ended, once it has.
    pub fn outcome(&self) -> Option<End> {
        self.outcome
    }

    pub fn ids(&self) -> impl Iterator<Item = StreamId> {
        self.streams.keys().copied()
    }

    /// Whether every stream has been moved out as done.
    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }

    /// How many streams opened by `opener` this side counts against `stream_limit`.
    pub fn counted(&self, opener: Opener) -> u64 {
        self.totals.counted[opener as usize]
    }

    /// Whether the application holds a stream that is not done: one it has not let go, and
    /// that is not being reset.
    pub fn held(&self) -> bool {
        self.totals.held > 0
    }

    /// Whether every byte this side wrote, and every end, arrived.
    pub fn delivered(&self) -> bool {
        self.totals.undelivered == 0
    }

    /// How much more the session's window lets this side write.
    pub fn session_room(&self) -> u64 {
        let window = self.limits.session_window_bytes;
        window.saturating_sub(self.totals.unacked)
    }

    /// The next pass visits this stream.
    pub fn visit(&mut self, id: StreamId) {
        self.due.insert(id);
    }

    /// The streams that the pass visits, which it takes.
    pub fn take_due(&mut self) -> BTreeSet<StreamId> {
        std::mem::take(&mut self.due)
    }

    fn begin(&mut self, id: StreamId, stream: Stream) {
        self.add(Totals::default(), stream.totals(id.opener));
        let entry = Entry {
            stream,
            reader: None,
            writer: None,
            windowed: None,
            ending: Waiters::default(),
        };
        self.streams.insert(id, entry);
        self.due.insert(id);
    }

    fn add(&mut self, before: Totals, now: Totals) {
        let sum = |total, [now, before]: [u64; 2]| total + now - before;
        self.totals = self.totals.each([now, before], sum);
    }

    /// Changes a stream, and does what follows. `None` if there is none of this id.
    fn update<R>(&mut self, id: StreamId, change: impl FnOnce(&mut Stream) -> R) -> Option<R> {
        let entry = self.streams.get_mut(&id)?;
        let before = entry.stream.totals(id.opener);
        let (readable, writable) = (entry.stream.readable(), entry.stream.writable());
        let written = entry.stream.live().map_or(0, Live::written);
        let result = change(&mut entry.stream);
        if let Stream::Live(live) = &entry.stream {
            self.received += live.theirs.received - readable.map_or(0, |(received, _)| received);
            self.acked += live.ours.acked - writable.map_or(0, |(acked, _)| acked);
            self.written += live.written() - written;
            if live.written() > written {
                entry.windowed = None;
            }
            if live.is_done() {
                let peer_total = live.theirs.read;
                entry.stream = Stream::Done(Done::Finished { peer_total });
            }
        }
        let now = entry.stream.totals(id.opener);
        let mut wakers = Vec::new();
        if entry.stream.readable() != readable {
            wakers.extend(entry.reader.take());
        }
        let writes = entry.stream.writable();
        if writes != writable {
            wakers.extend(entry.writer.take());
        }
        // One that waits for the session's window has no more use for it.
        if writes.is_none_or(|(_, ended)| ended) {
            let place = entry.windowed.take();
            wakers.extend(place.and_then(|place| self.windowed.wakers.remove(&place)));
        }
        self.add(before, now);
        for waker in wakers {
            waker.wake();
        }
        if now.unacked < before.unacked {
            self.windowed.wake();
        }
        Some(result)
    }

    /// Changes a live stream, for the next pass to visit. `None` if the stream is not live.
    pub fn change<R>(&mut self, id: StreamId, change: impl FnOnce(&mut Live) -> R) -> Option<R> {
        self.live(id)?;
        self.due.insert(id);
        self.update_live(id, change)
    }

    /// A pass sent this of a live stream, which leaves nothing for the next.
    pub fn sent(&mut self, id: StreamId, sent: Sent) {
        self.update_live(id, |live| live.sent(sent));
    }

    fn update_live<R>(&mut self, id: StreamId, change: impl FnOnce(&mut Live) -> R) -> Option<R> {
        let change = |stream: &mut Stream| match stream {
            Stream::Live(live) => Some(change(live)),
            Stream::Reset { .. } | Stream::Done(_) => None,
        };
        self.update(id, change).flatten()
    }

    /// This side resets a stream, if it is live. Its halves are dropped.
    pub fn reset(&mut self, id: StreamId, code: u64) -> bool {
        if self.live(id).is_none() {
            return false;
        }
        self.due.insert(id);
        self.update(id, |stream| {
            let ended = stream
                .live()
                .is_some_and(|live| live.ours.end >= OurEnd::Sent && live.acknowledged_end());
            *stream = Stream::Reset { code, ended };
        });
        true
    }

    /// The peer reset a stream. That is answered with the same code, unless this side reset it
    /// first, so it is done.
    pub fn peer_reset(&mut self, id: StreamId, code: u64) {
        self.due.insert(id);
        self.update(id, |stream| {
            let (code, by_peer) = match stream {
                Stream::Live(_) => (code, true),
                Stream::Reset { code, .. } => (*code, false),
                Stream::Done(_) => return,
            };
            *stream = Stream::Done(Done::Reset { code, by_peer });
        });
    }

    /// The peer acknowledged this side's half, and its end if `ended`.
    pub fn acknowledged(
        &mut self,
        id: StreamId,
        received: u64,
        ended: bool,
    ) -> Option<Result<(), Broken>> {
        if let Some(&Stream::Reset { code, ended: true }) = self.stream(id)
            && ended
        {
            self.due.insert(id);
            let by_peer = false;
            self.update(id, |stream| {
                *stream = Stream::Done(Done::Reset { code, by_peer });
            });
        }
        self.change(id, |live| live.ack(received, ended))
    }

    /// The stream's reader waits until there is more to read, or no more will come.
    pub fn wait_to_read(&mut self, id: StreamId, waker: &Waker) {
        if let Some(entry) = self.streams.get_mut(&id) {
            entry.reader = Some(waker.clone());
        }
    }

    /// The stream's writer waits for room in the stream's window, or in the `session`'s.
    pub fn wait_to_write(&mut self, id: StreamId, session: bool, waker: &Waker) {
        let Some(entry) = self.streams.get_mut(&id) else {
            return;
        };
        if session {
            self.windowed.wait(&mut entry.windowed, waker);
        } else {
            entry.writer = Some(waker.clone());
        }
    }

    /// Opens a stream of this side's.
    pub fn open(&mut self) -> StreamId {
        self.opened += 1;
        let id = StreamId {
            opener: Opener::Local,
            number: self.opened,
        };
        self.begin(id, Stream::Live(Live::default()));
        id
    }

    /// The peer names a stream: one that there has been, or else one that it opens with that, if the
    /// session's limits allow it. Whether it may.
    pub fn named(&mut self, id: StreamId) -> bool {
        self.streams.contains_key(&id)
            || self.done.contains_key(&id)
            || (id.opener == Opener::Peer && self.arrive(id.number))
    }

    fn arrive(&mut self, number: u64) -> bool {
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
        let stream = if self.closed {
            // No one will take it: it is reset at once.
            let ended = false;
            Stream::Reset { code: 0, ended }
        } else {
            self.incoming.push_back(id);
            self.accepting.wake();
            Stream::Live(Live::default())
        };
        self.begin(id, stream);
        self.arrived += 1;
        self.peer_highest = self.peer_highest.max(number);
        true
    }

    /// The next stream of the peer's that the application has not taken.
    pub fn take_incoming(&mut self) -> Option<StreamId> {
        self.incoming.pop_front()
    }

    /// The application closed the session: it opens no more streams, and the peer's streams it
    /// has not taken are reset.
    pub fn close(&mut self) {
        self.closed = true;
        for id in std::mem::take(&mut self.incoming) {
            self.reset(id, 0);
        }
        self.accepting.wake();
        self.opening.wake();
    }

    /// Moves each of `changed` that is done out of `streams`, wakes whoever waits on it, and
    /// returns them.
    pub fn settle(&mut self, changed: &BTreeSet<StreamId>) -> BTreeSet<StreamId> {
        let mut settled = BTreeSet::new();
        for &id in changed {
            let Some(&Stream::Done(done)) = self.stream(id) else {
                continue;
            };
            self.add(Stream::Done(done).totals(id.opener), Totals::default());
            self.done.insert(id, done);
            if let Some(mut entry) = self.streams.remove(&id) {
                entry.ending.wake();
            }
            settled.insert(id);
        }
        if !settled.is_empty() {
            self.opening.wake();
        }
        #[cfg(test)]
        self.check();
        settled
    }

    /// The totals are those that going through every stream gives, and no one waits for what is
    /// there.
    #[cfg(test)]
    fn check(&self) {
        let all = self.streams.iter();
        let each = all.map(|(id, entry)| entry.stream.totals(id.opener));
        let sum = |a: Totals, b| a.each([b], |a, [b]| a + b);
        assert_eq!(each.fold(Totals::default(), sum), self.totals);
        for (id, entry) in &self.streams {
            let live = entry.stream.live();
            let to_read = live.is_none_or(|live| live.has_unread() || live.to_say().1);
            assert!(entry.reader.is_none() || !to_read, "{id:?} can be read");
            let window = self.limits.stream_window_bytes;
            let full = live.is_some_and(|live| live.unacked().1.len() as u64 >= window);
            let ended = live.is_none_or(Live::ended);
            let writes = entry.writer.is_some() && (ended || !full);
            assert!(!writes, "{id:?} can be written, or has ended");
            let place = entry.windowed.as_ref();
            let waits = place.is_some_and(|place| self.windowed.wakers.contains_key(place));
            assert!(!ended || !waits, "{id:?} ended");
        }
        assert!(self.windowed.wakers.is_empty() || self.session_room() == 0);
        let full = self.counted(Opener::Local) >= self.limits.stream_limit;
        assert!(self.opening.wakers.is_empty() || full);
    }

    /// The peer's `Finish` arrived, saying it opened `opened` streams.
    pub fn finish_heard(&mut self, opened: u64) {
        self.peer_opened = Some(opened);
        self.accepting.wake();
    }

    /// Whether every stream the peer will open has arrived.
    pub fn no_more_arrive(&self) -> bool {
        self.peer_opened == Some(self.arrived)
    }

    /// Records how the session ended, and wakes every handle so it sees it.
    pub fn end(&mut self, outcome: End) {
        self.outcome = Some(outcome);
        for entry in self.streams.values_mut() {
            for waker in entry.reader.take().into_iter().chain(entry.writer.take()) {
                waker.wake();
            }
            entry.ending.wake();
        }
        self.accepting.wake();
        self.opening.wake();
        self.windowed.wake();
    }

    /// How many wait for anything in the book, but for a stream's own reader and writer.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        let ending = self.streams.values().map(|entry| entry.ending.wakers.len());
        self.accepting.wakers.len()
            + self.opening.wakers.len()
            + self.windowed.wakers.len()
            + ending.sum::<usize>()
    }

    /// Those that wait for a stream to be done.
    pub fn awaiting_end(&mut self, id: StreamId) -> Option<&mut Waiters> {
        Some(&mut self.streams.get_mut(&id)?.ending)
    }

    /// How `id` ended, once it has: done, or not done when the session ended.
    pub fn ending(&self, id: StreamId) -> Option<Ending> {
        match self.done.get(&id) {
            Some(Done::Finished { .. }) => Some(Ending::Finished),
            Some(&Done::Reset { code, by_peer }) => Some(Ending::Reset { code, by_peer }),
            None => self.outcome.map(Ending::Unfinished),
        }
    }

    /// The code of a stream that was reset, and whether the peer did it.
    pub fn was_reset(&self, id: StreamId) -> Option<(u64, bool)> {
        match (self.stream(id), self.done.get(&id)) {
            (Some(Stream::Reset { code, .. }), _) => Some((*code, false)),
            (Some(Stream::Done(Done::Reset { code, by_peer })), _)
            | (None, Some(Done::Reset { code, by_peer })) => Some((*code, *by_peer)),
            _ => None,
        }
    }
}
