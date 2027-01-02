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
    future::poll_fn,
    io,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll},
};

use portal_core::manifest::Session;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::Notify,
};

use crate::{
    book::{Book, Live, Place},
    pipe::End,
};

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
        // After a panic under the lock, the session still ends for whoever holds a stream.
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens a stream, once this side holds fewer than `stream_limit` of its own.
    pub async fn open(self: &Arc<Self>) -> io::Result<PortalStream> {
        let mut place = Place::new(self.clone(), |book| Some(&mut book.opening));
        let id = poll_fn(|context| {
            let mut book = self.lock();
            if let Some(outcome) = book.outcome() {
                return Poll::Ready(Err(ended(outcome)));
            }
            if book.closed() {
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
            Poll::Ready(Ok(book.open()))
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
            if let Some(id) = book.take_incoming() {
                return Poll::Ready(Some(id));
            }
            if book.closed() || book.outcome().is_some() || book.no_more_arrive() {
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
        self.lock().close();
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
///
/// Either side opens streams, and none goes before another. An application that wants an order
/// schedules its own writes, and one that lets only one side open resets what the other opens.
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
        if self.streams.lock().reset(self.id, code) {
            self.streams.notify.notify_one();
        }
    }

    /// The code the peer reset the stream with, if it did.
    pub fn reset_by_peer(&self) -> Option<u64> {
        let reset = self.streams.lock().was_reset(self.id);
        reset.and_then(|(code, by_peer)| by_peer.then_some(code))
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
        self.streams.lock().change(self.id, Live::let_go);
        self.streams.notify.notify_one();
    }

    /// The error that a stream gives once it was reset.
    fn was_reset(book: &Book, id: StreamId) -> Option<io::Error> {
        let (code, by_peer) = book.was_reset(id)?;
        Some(reset(code, by_peer))
    }
}

/// Resolves with how `id` ended, once it has.
pub(crate) fn until_done(streams: Arc<Streams>, id: StreamId) -> impl Future<Output = Ending> {
    let mut place = Place::new(streams.clone(), move |book| book.awaiting_end(id));
    poll_fn(move |context| {
        let mut book = streams.lock();
        match book.ending(id) {
            Some(ending) => Poll::Ready(ending),
            None => {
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
        if let Some(error) = PortalStream::was_reset(&book, this.id) {
            return Poll::Ready(Err(error));
        }
        let window = book.limits.stream_window_bytes;
        let Some(live) = book.live(this.id) else {
            // Done, and not by a reset: every byte was read, and the end.
            return Poll::Ready(Ok(()));
        };
        let (_, read_all) = live.to_say();
        if out.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        if live.has_unread() {
            // The pipe acknowledges what was read once the stream is drained, or once a quarter
            // of its window is: often enough that the peer never waits on it.
            let tell = book.change(this.id, |live| {
                live.read(out);
                !live.has_unread() || live.unsaid() >= (window / 4).max(1)
            });
            drop(book);
            if tell == Some(true) {
                this.streams.notify.notify_one();
            }
            return Poll::Ready(Ok(()));
        }
        if read_all {
            return Poll::Ready(Ok(()));
        }
        if let Some(outcome) = book.outcome() {
            return Poll::Ready(Err(ended(outcome)));
        }
        book.wait_to_read(this.id, context.waker());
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
        if let Some(error) = PortalStream::was_reset(&book, this.id) {
            return Poll::Ready(Err(error));
        }
        if let Some(outcome) = book.outcome() {
            return Poll::Ready(Err(ended(outcome)));
        }
        let Some(live) = book.live(this.id) else {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the stream is done",
            )));
        };
        let ended = || {
            let error = "this side of the stream has ended";
            Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, error)))
        };
        if live.ended() {
            return ended();
        }
        if bytes.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let (_, unacked) = live.unacked();
        let stream_window = book.limits.stream_window_bytes;
        let stream_room = stream_window.saturating_sub(unacked.len() as u64);
        let room = stream_room.min(book.session_room()).min(bytes.len() as u64) as usize;
        if room == 0 {
            book.wait_to_write(this.id, stream_room > 0, context.waker());
            return Poll::Pending;
        }
        if book.change(this.id, |live| live.write(&bytes[..room])) != Some(true) {
            return ended();
        }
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
        if let Some(error) = PortalStream::was_reset(&book, this.id) {
            return Poll::Ready(Err(error));
        }
        // A write that waits fails now.
        book.change(this.id, Live::finish);
        drop(book);
        this.streams.notify.notify_one();
        Poll::Ready(Ok(()))
    }
}
