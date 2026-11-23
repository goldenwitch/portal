//! A `Portal` is one side of a session (Step 12). Every tunnel its pitcher or catcher makes
//! carries the session's one HTTP/3 request, whose two bodies carry each side's messages:
//!
//! - `Hello` joins a tunnel to the session. One that does not verify, or that names another
//!   session, closes its tunnel. A portal pairs with the first key that joins and answers
//!   it with an `Ack` of how much of that peer's stream it has received: the tunnel's catcher
//!   at once, its pitcher once the catcher's `Ack` has arrived, so a pitcher's session never
//!   starts after its catcher's. The first `Ack` each way establishes the tunnel. From then the
//!   pair is for life, so bytes never mix between members; until then, a pair can be released
//!   (`Pipe::release`).
//! - Bytes travel as `Data` at their stream offset on one tunnel at a time and are acknowledged
//!   with `Ack`. The writer keeps what is unacknowledged and sends it again on the next tunnel
//!   if one fails; the reader drops what it already has. `End` gives a stream's length.
//! - A portal is at the Dropspots only while no tunnel carries it, as Step 12 lets it be:
//!   it publishes, polls, or both, as its `Find` says, until it is `Linked`, then retires its
//!   publication and stops polling, and starts again when its last established tunnel is
//!   lost. Once a tunnel was established the session has started: what it published under the
//!   group key retires at that moment, and from then it publishes and polls under its
//!   `rejoin_key`, so only its peer finds it.
//! - A side ends its HTTP/3 bodies once its own bytes and end are acknowledged and it has every
//!   byte of the peer's, so either side that has read a body's end and ended its own closes
//!   that tunnel knowing nothing is in flight either way.

use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use http::{Method, Request, Response, StatusCode};
use portal_core::{
    failure::Failure,
    knock::Pins,
    manifest::Lifecycle,
    session::{DATA_LIMIT_BYTES, HELLO_BYTES, Peer, SessionKey},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf},
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::Instant,
};
use zeroize::Zeroizing;

use crate::{
    CatchTelemetry, Catcher, CatcherTunnel, Error, Member, OsEntropy, PitchTelemetry, Pitcher,
    PitcherTunnel, Publication, PublicationState, PublicationStatus, WriteTelemetry,
    catcher::Keys,
    pitcher::DiscoveryKey,
    platform::{later, or_never},
    state::{Cell, Component, Contract, Counts, Observed, Sink, Status},
    tunnel::H3_NO_ERROR,
};

/// The most bytes written but not yet acknowledged; past it, writes wait.
const WINDOW: usize = 1 << 20;
/// The longest frame: a kind, an offset, and a full `Data` payload.
const MAX_FRAME: usize = 1 + 8 + DATA_LIMIT_BYTES;
/// The bytes the local side's pipe buffers in each direction.
const PIPE_BYTES: usize = 64 * 1024;
/// Tunnel events waiting for the pipe; past it, tunnels stop reading and QUIC's flow control
/// holds the peer back.
const EVENTS: usize = 16;
/// The QUIC error code of a tunnel closed before its pipe completed: RFC 9114's
/// `H3_GENERAL_PROTOCOL_ERROR`.
const SEVERED: u32 = 0x101;
/// How long teardown lets a closed tunnel's endpoint keep telling its peer. The close leaves at
/// once; this covers resending it to packets that still arrive, and bounds the wait for a
/// connection closed mid-handshake, which drains for three of its unmeasured, second-long PTOs.
const CLOSE_GRACE: Duration = Duration::from_secs(1);

const HELLO: u8 = 0;
const DATA: u8 = 1;
const ACK: u8 = 2;
const END: u8 = 3;

/// One message of Step 12's conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    /// Step 12's `Hello`: the sender's session key, and its signature of this tunnel's pins.
    Hello([u8; HELLO_BYTES]),
    /// Stream bytes at an offset.
    Data(u64, Bytes),
    /// The sender has received this much of the peer's stream, and its end when `ended`.
    Ack { received: u64, ended: bool },
    /// The sender's stream ends after this many bytes.
    End(u64),
}

impl Frame {
    fn encode(&self) -> Bytes {
        let mut body = BytesMut::new();
        match self {
            Self::Hello(hello) => {
                body.put_u8(HELLO);
                body.put_slice(hello);
            }
            Self::Data(offset, bytes) => {
                body.put_u8(DATA);
                body.put_u64(*offset);
                body.put_slice(bytes);
            }
            Self::Ack { received, ended } => {
                body.put_u8(ACK);
                body.put_u64(*received);
                body.put_u8(u8::from(*ended));
            }
            Self::End(total) => {
                body.put_u8(END);
                body.put_u64(*total);
            }
        }
        let mut frame = BytesMut::with_capacity(4 + body.len());
        frame.put_u32(body.len() as u32);
        frame.put(body);
        frame.freeze()
    }

    /// The frame `body` holds, accepting only the schema.
    fn decode(mut body: Bytes) -> Option<Self> {
        let kind = body.try_get_u8().ok()?;
        let frame = match (kind, body.len()) {
            (HELLO, HELLO_BYTES) => Self::Hello(body[..].try_into().ok()?),
            (DATA, length) if length > 8 => Self::Data(body.get_u64(), body),
            (ACK, 9) => {
                let received = body.get_u64();
                let ended = match body.get_u8() {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                Self::Ack { received, ended }
            }
            (END, 8) => Self::End(body.get_u64()),
            _ => return None,
        };
        Some(frame)
    }
}

/// Splits a body into frames.
#[derive(Default)]
struct Decoder {
    buffer: BytesMut,
}

impl Decoder {
    /// The frames `chunk` completes, or `None` for a body that breaks the schema.
    fn push(&mut self, chunk: impl Buf) -> Option<Vec<Frame>> {
        self.buffer.put(chunk);
        let mut frames = Vec::new();
        while self.buffer.len() >= 4 {
            let length = u32::from_be_bytes(self.buffer[..4].try_into().expect("4 bytes")) as usize;
            if length == 0 || length > MAX_FRAME {
                return None;
            }
            if self.buffer.len() < 4 + length {
                break;
            }
            self.buffer.advance(4);
            frames.push(Frame::decode(self.buffer.split_to(length).freeze())?);
        }
        Some(frames)
    }
}

/// How far the application has closed its side of the pipe. It only moves up: `close` and
/// `abort` raise it to their own level, so any interleaving of them gives the highest; `shutdown`
/// ends the stream and leaves it as it is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Local {
    #[default]
    Open,
    /// `close`, or the handle dropped: the pipe keeps finding a peer until it stops.
    Closed,
    /// `abort`.
    Aborted,
}

/// How a pipe ended, decided once from this side's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Every byte this side wrote, and its end, reached the peer's pipe, which acknowledged
    /// them; and every byte and the end of the peer's reached this one, unless the application
    /// closed first. A pipe acknowledges what reaches it, not what its application reads. A pipe
    /// closed with nothing written before any link was established had nothing to deliver, and
    /// is `Delivered` too.
    Delivered,
    /// Aborted, closed with its end unacknowledged when patience ran out, or undecided when the
    /// pipe's task was dropped.
    Abandoned,
    /// The pipe broke before it finished: reads and writes fail.
    Broken(Lost),
}

/// Why a pipe broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// No peer was found within `Find::within`, or the pair went `rejoin_budget_seconds`
    /// without an established link.
    Peer,
    /// The member retired while no established link was up.
    Retired,
}

/// Where a pipe is, from its own evidence.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PortalStatus {
    /// No link was ever established: finding its peer.
    #[default]
    Unpaired,
    /// Paired, with an established link: nothing is published and no Dropspot is read.
    Linked,
    /// Paired, and every link lost: finding the peer again, for `rejoin_budget_seconds`.
    Rejoining,
    /// Every byte and the end arrived both ways: no more finding.
    Finished,
    /// The outcome, decided once and before its effect.
    Stopping(End),
    /// Torn down: publishing and catching have stopped, every launched write has its outcome,
    /// and every tunnel was closed. Unless the pipe was aborted, teardown also joined every
    /// tunnel's task and gave each peer a grace to be told; any task left is aborted.
    Ended(End),
}

impl PortalStatus {
    /// Whether the pipe still looks for its peer whenever no tunnel carries it.
    fn is_finding(self) -> bool {
        matches!(self, Self::Unpaired | Self::Linked | Self::Rejoining)
    }
}

impl Status for PortalStatus {
    fn is_valid(self, to: Self) -> bool {
        match (self, to) {
            (Self::Unpaired | Self::Rejoining, Self::Linked)
            | (Self::Linked, Self::Rejoining)
            | (Self::Linked | Self::Rejoining, Self::Finished) => true,
            (Self::Stopping(decided), Self::Ended(end)) => decided == end,
            (Self::Stopping(_) | Self::Ended(_), _) => false,
            (_, Self::Stopping(_)) => true,
            _ => false,
        }
    }
}

/// A portal's state: its status, its own verbs, the pipe's progress, and the counters of
/// everything that finds its peer. It settles once `Ended`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PortalState {
    pub status: PortalStatus,
    /// The handle's `close` or `abort`, published before the pipe can act on it.
    pub local: Local,
    pub progress: Progress,
    /// Summed over every publication, renewals included.
    pub writes: WriteTelemetry,
    pub pitch: PitchTelemetry,
    pub catch: CatchTelemetry,
}

impl PortalState {
    /// How the pipe ended, once it has.
    pub fn ended(&self) -> Option<End> {
        match self.status {
            PortalStatus::Ended(end) => Some(end),
            _ => None,
        }
    }
}

/// The pipe's own fields of a portal's state.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Tunnels handed to the pipe, in either role.
    pub tunnels: u64,
    /// Links on which both sides accepted.
    pub established: u64,
    /// Tunnels this side closed because their `Hello` named another session.
    pub refused: u64,
    /// Established links that went down before the pipe finished.
    pub lost: u64,
    /// Bytes the pipe read from the application.
    pub written: u64,
    /// Bytes of those the peer acknowledged.
    pub acked: u64,
    /// Bytes of the peer's stream that arrived.
    pub received: u64,
    /// The pipe read the application's end, after every byte before it.
    pub local_ended: bool,
    /// Every byte written, and the end, were acknowledged: this side's bytes arrived.
    pub end_acked: bool,
    /// The peer's end, and every byte before it, arrived.
    pub peer_ended: bool,
}

impl Contract for PortalState {
    type Status = PortalStatus;

    fn status(&self) -> PortalStatus {
        self.status
    }

    fn set_status(&mut self, status: PortalStatus) {
        self.status = status;
    }

    fn is_settled(&self) -> bool {
        matches!(self.status, PortalStatus::Ended(_))
    }
}

impl Component for PortalState {
    type Counts = ();

    fn counts(&self) -> &() {
        &()
    }
}

/// A `Sink` into one field of a portal's state.
fn sink<C: Counts>(
    state: &Arc<Cell<PortalState>>,
    field: fn(&mut PortalState) -> &mut C,
) -> Sink<C> {
    let state = state.clone();
    Arc::new(move |delta: &C| state.update(|connection| field(connection).add(delta)))
}

/// A portal: a byte pipe to one other member of the group, whichever tunnels carry its bytes.
/// `close`, `abort`, and dropping it are synchronous; `state` shows how the pipe ends.
pub struct Portal {
    /// The application's half of the pipe, until it closes or aborts.
    local: Option<DuplexStream>,
    state: Arc<Cell<PortalState>>,
    addresses: Vec<SocketAddr>,
    severs: mpsc::UnboundedSender<oneshot::Sender<u64>>,
}

/// How a portal finds its peer, composed of its parts: `pitch` to be found, `catch` to look,
/// `and` for both, and `within` to give up. Two portals meet when one pitches and the other
/// catches.
#[derive(Debug, Clone)]
pub struct Find {
    /// Where it reads knocks, and what it publishes: the bound addresses when empty.
    pitch: Option<(Vec<SocketAddr>, Vec<SocketAddr>)>,
    catch: bool,
    within: Option<Duration>,
}

impl Find {
    /// Be found: read knocks at sockets bound at `listen`, and publish their addresses.
    pub fn pitch(listen: &[SocketAddr]) -> Self {
        Self {
            pitch: Some((listen.to_vec(), Vec::new())),
            catch: false,
            within: None,
        }
    }

    /// Look for the peer. It needs no address.
    pub fn catch() -> Self {
        Self {
            pitch: None,
            catch: true,
            within: None,
        }
    }

    /// Every part of this and of `other`; where both have one, `other`'s.
    pub fn and(self, other: Self) -> Self {
        Self {
            pitch: other.pitch.or(self.pitch),
            catch: self.catch || other.catch,
            within: other.within.or(self.within),
        }
    }

    /// Publish `addresses`, where knocks reach a listening address, in place of the listening
    /// addresses: a portal behind a forwarded port publishes its public one. It changes nothing
    /// without `pitch`.
    pub fn advertise(mut self, addresses: Vec<SocketAddr>) -> Self {
        if let Some((_, advertise)) = &mut self.pitch {
            *advertise = addresses;
        }
        self
    }

    /// Give up, breaking the pipe with `DeadlineExceeded`, when no peer is found within `time`
    /// of opening. Without it a portal looks until it is closed.
    pub fn within(mut self, time: Duration) -> Self {
        self.within = Some(time);
        self
    }
}

impl Member {
    /// Opens the pipe, finding its peer as `find` says, for as long as no tunnel carries the
    /// pipe. Bytes can be written at once; they leave once a peer is found.
    pub fn connect(self: &Arc<Self>, find: Find) -> Result<Portal, Error> {
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let session = SessionKey::generate(&self.parameters.protocol, &mut OsEntropy)
            .map_err(|_| Error::new(Failure::InvalidState, "secure entropy unavailable"))?;
        let lifecycle = self.key.manifest().settings().lifecycle;
        let (advert, keys) = (Adverts::default(), Keys::group());
        let group_key = Zeroizing::new(*self.key.group_key());
        let discovery = (advert.clone(), keys.clone());
        let mut pipe = Pipe::new(session, group_key, discovery, lifecycle, state.clone());
        pipe.find_within = find.within;
        let (tunnels, found) = mpsc::channel(EVENTS);

        // The pitching part: sockets, a publication, and the task that keeps one.
        let mut addresses = Vec::new();
        let (pitcher, publisher) = match find.pitch {
            Some((listen, advertise)) => {
                let pitcher = Pitcher::bind(
                    self,
                    &listen,
                    Some(sink(&state, |connection| &mut connection.pitch)),
                )?;
                addresses = pitcher.local_addresses().to_vec();
                let advertise = if advertise.is_empty() {
                    addresses.clone()
                } else {
                    advertise
                };
                if advertise
                    .iter()
                    .any(|address| address.ip().is_unspecified())
                {
                    return Err(Error::new(
                        Failure::InvalidMessage,
                        "an unspecified address cannot be published; advertise where knocks arrive",
                    ));
                }
                let writes = sink(&state, |connection| &mut connection.writes);
                let publication =
                    pitcher.publish_with(advertise.clone(), Some(writes.clone()), None)?;
                advert.lock().expect("advert lock").publication = Some(publication);
                let pitcher = Arc::new(pitcher);
                let publisher = tokio::spawn(publish_while_unlinked(
                    self.clone(),
                    pitcher.clone(),
                    Published {
                        addresses: advertise,
                        writes,
                        advert,
                        state: state.clone(),
                    },
                    state.observe(),
                    tunnels.clone(),
                ));
                (Some(pitcher), publisher)
            }
            None => (None, tokio::spawn(async { Vec::new() })),
        };
        // The catching part: the task that polls.
        let catching = if find.catch {
            let catch = sink(&state, |connection| &mut connection.catch);
            tokio::spawn(catch_while_unlinked(
                self.clone(),
                catch,
                keys,
                state.observe(),
                tunnels,
            ))
        } else {
            tokio::spawn(async {})
        };

        let (local, far) = tokio::io::duplex(PIPE_BYTES);
        let (severs, orders) = mpsc::unbounded_channel();
        let finders = (publisher, catching);
        tokio::spawn(pipe.run(self.clone(), pitcher, far, found, orders, finders));
        Ok(Portal {
            local: Some(local),
            state,
            addresses,
            severs,
        })
    }
}

impl Portal {
    /// Turns the `portal.key` at `path` and opens a portal to another member of its group, as
    /// `Member::turn` and `Member::connect` do.
    pub fn open(path: impl AsRef<Path>, find: Find) -> Result<Self, Error> {
        Member::turn(path)?.connect(find)
    }

    pub fn state(&self) -> Observed<PortalState> {
        self.state.observe()
    }

    /// The addresses the portal reads knocks at: none unless it pitches.
    pub fn local_addresses(&self) -> &[SocketAddr] {
        &self.addresses
    }

    /// Closes the handle: the pipe goes on sending every byte it wrote, then its end, until
    /// they are acknowledged or it ends without them (`End`), and acknowledges and discards
    /// whatever the peer still sends. Reads and writes fail with `NotConnected` from now on.
    /// Idempotent.
    pub fn close(&mut self) {
        self.raise(Local::Closed);
        self.local = None;
    }

    /// Abandons the pipe: every tunnel closes now, and bytes not yet delivered are lost.
    /// Idempotent; it also cuts a closing pipe's grace short.
    pub fn abort(&mut self) {
        self.raise(Local::Aborted);
        self.local = None;
    }

    /// Once the pipe has an established link, closes every established link, as a lost path
    /// would, so a test can show the pipe finds its peer again and loses nothing. Returns how
    /// many it closed, or 0 if the pipe ended first.
    #[doc(hidden)]
    pub async fn sever_tunnels(&self) -> u64 {
        let (reply, severed) = oneshot::channel();
        if self.severs.send(reply).is_err() {
            return 0;
        }
        severed.await.unwrap_or(0)
    }

    /// Moves `local` up to `target`, unless the pipe has ended.
    fn raise(&self, target: Local) {
        self.state
            .update(|state| state.local = state.local.max(target));
    }

    fn is_broken(&self) -> bool {
        matches!(
            self.state.now().status,
            PortalStatus::Stopping(End::Broken(_)) | PortalStatus::Ended(End::Broken(_))
        )
    }
}

fn not_connected() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the connection was closed")
}

fn broken() -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionAborted,
        "the pipe broke: its peer was lost, or its member retired",
    )
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.close();
    }
}

impl AsyncRead for Portal {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let Some(local) = this.local.as_mut() else {
            return Poll::Ready(Err(not_connected()));
        };
        let (before, room) = (buffer.filled().len(), buffer.remaining());
        let read = Pin::new(local).poll_read(context, buffer);
        // A pipe that broke ends without the peer's end: that is an error, not end of file.
        if matches!(read, Poll::Ready(Ok(())))
            && room > 0
            && buffer.filled().len() == before
            && this.is_broken()
        {
            return Poll::Ready(Err(broken()));
        }
        read
    }
}

impl AsyncWrite for Portal {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if this.local.is_some() && this.is_broken() {
            return Poll::Ready(Err(broken()));
        }
        match this.local.as_mut() {
            Some(local) => Pin::new(local).poll_write(context, buffer),
            None => Poll::Ready(Err(not_connected())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.local.as_mut() {
            Some(local) => Pin::new(local).poll_flush(context),
            None => Poll::Ready(Err(not_connected())),
        }
    }

    /// Ends this side of the pipe: the peer reads the end once it has every byte before it.
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.local.as_mut() {
            Some(local) => Pin::new(local).poll_shutdown(context),
            None => Poll::Ready(Err(not_connected())),
        }
    }
}

enum Tunnel {
    Pitched(Box<PitcherTunnel>),
    Caught(Box<CatcherTunnel>),
}

impl Tunnel {
    fn quic(&self) -> &quinn::Connection {
        match self {
            Self::Pitched(tunnel) => tunnel.quic(),
            Self::Caught(tunnel) => tunnel.quic(),
        }
    }

    fn pins(&self) -> Pins {
        match self {
            Self::Pitched(tunnel) => *tunnel.pins(),
            Self::Caught(tunnel) => *tunnel.pins(),
        }
    }

    /// When its handshake completed.
    fn ready(&self) -> Instant {
        match self {
            Self::Pitched(tunnel) => tunnel.ready,
            Self::Caught(tunnel) => tunnel.ready,
        }
    }
}

/// A tunnel on its way to the pipe. A caught one comes with the sender its catcher waits on:
/// the pipe drops it once the tunnel carries the session or is gone.
type Found = (Tunnel, Option<oneshot::Sender<()>>);

/// What a pipe advertises, shared by the pipe and its publisher under one lock, so a publication
/// is never made or kept under a key the session has left.
#[derive(Default)]
struct Advert {
    /// The session's `rejoin_key`, from when the session starts: what it publishes under in
    /// place of the group key.
    key: Option<DiscoveryKey>,
    /// The publication kept while no tunnel carries the pipe.
    publication: Option<Publication>,
}

type Adverts = Arc<Mutex<Advert>>;

/// Whether no tunnel carries the pipe while it still finds its peer.
fn is_unlinked(state: &PortalState) -> bool {
    matches!(
        state.status,
        PortalStatus::Unpaired | PortalStatus::Rejoining
    )
}

/// What a pipe publishes: its addresses, where its writes are counted, its advert, and the
/// state a failed publish is reported to.
struct Published {
    addresses: Vec<SocketAddr>,
    writes: Sink<WriteTelemetry>,
    advert: Adverts,
    state: Arc<Cell<PortalState>>,
}

/// Keeps a publication while no tunnel carries the pipe, renewing it once it ends, and retires
/// it once the pipe is `Linked`. Hands every tunnel the pitcher accepts to the pipe, until the
/// pipe stops finding. Returns the state of every publication it made that had not settled,
/// for teardown to wait on.
async fn publish_while_unlinked(
    member: Arc<Member>,
    pitcher: Arc<Pitcher>,
    published: Published,
    mut state: Observed<PortalState>,
    tunnels: mpsc::Sender<Found>,
) -> Vec<Observed<PublicationState>> {
    let period = i64::try_from(member.parameters.round_period_ms).unwrap_or(i64::MAX);
    let advert = || published.advert.lock().expect("advert lock");
    let mut published_ms = member.clock.now_ms();
    // Whether the last publish made a publication.
    let mut published_ok = true;
    let mut publications: Vec<_> = advert()
        .publication
        .iter()
        .map(Publication::state)
        .collect();
    loop {
        let unlinked = is_unlinked(&state.now());
        if !unlinked {
            // A tunnel carries the pipe: it advertises nothing until none does. A handshake
            // still running for the publication fails with it.
            drop(advert().publication.take());
        }
        // A renewal reads only the publication's status. One that follows a publication which
        // ended by itself, or a publish that failed, waits a round period after the last
        // publish, so neither can make it spin. A publication retired for a tunnel is replaced
        // at once when the tunnel is lost: Step 12 has one active whenever none carries.
        let renew_at = published_ms.saturating_add(period);
        let current = advert().publication.as_ref().map(Publication::state);
        let due = async {
            if !unlinked {
                std::future::pending::<()>().await;
            }
            match current {
                Some(mut current) => {
                    let _ = current
                        .until(|state| state.status != PublicationStatus::Active)
                        .await;
                    member.clock.sleep_until_ms(renew_at).await;
                }
                None if !published_ok => member.clock.sleep_until_ms(renew_at).await,
                None => {}
            }
        };
        tokio::select! {
            biased;
            changed = state.until(|state| {
                !state.status.is_finding() || is_unlinked(state) != unlinked
            }) => match changed {
                Ok(now) if now.status.is_finding() => {}
                _ => break,
            },
            pitched = pitcher.accept() => {
                // A tunnel whose handshake completed before its publication retired is kept.
                let Some(tunnel) = pitched else {
                    stops_finding(&mut state).await;
                    break;
                };
                if tunnels.send((Tunnel::Pitched(Box::new(tunnel)), None)).await.is_err() {
                    break;
                }
            }
            () = due => {
                if !member.is_open() {
                    break;
                }
                // Made under the advert's lock, with the key read under it: the session cannot
                // start between the two.
                let mut advert = advert();
                // The old publication goes first so the new one is not refused for its place.
                drop(advert.publication.take());
                let renewed = pitcher.publish_with(
                    published.addresses.clone(),
                    Some(published.writes.clone()),
                    advert.key.clone(),
                );
                published_ok = renewed.is_ok();
                match renewed {
                    Ok(publication) => {
                        publications.retain(|published| !published.now().is_settled());
                        publications.push(publication.state());
                        advert.publication = Some(publication);
                    }
                    // The platform could not publish: the portal reports it and tries again.
                    Err(error) => published.state.fail(error.failure()),
                }
                drop(advert);
                published_ms = member.clock.now_ms();
            }
        }
    }
    drop(advert().publication.take());
    publications
}

/// Resolves once the pipe stops finding its peer.
async fn stops_finding(state: &mut Observed<PortalState>) {
    let _ = state.until(|state| !state.status.is_finding()).await;
}

/// Catches while no tunnel carries the pipe, and hands each tunnel to the pipe. A catcher polls
/// from when it is made until it drops, so one lives only that long: a `Linked` pipe reads no
/// Dropspot. It knocks for one tunnel at a time: while a caught tunnel may still come to carry
/// the session, another knock would spend a window on a handshake the session's start ends,
/// which its pitcher never answers and this catcher would wait out. Returns once the pipe stops
/// finding.
async fn catch_while_unlinked(
    member: Arc<Member>,
    catch: Sink<CatchTelemetry>,
    keys: Arc<Mutex<Keys>>,
    mut state: Observed<PortalState>,
    tunnels: mpsc::Sender<Found>,
) {
    loop {
        match state
            .until(|state| is_unlinked(state) || !state.status.is_finding())
            .await
        {
            Ok(now) if is_unlinked(&now) => {}
            _ => return,
        }
        let catcher = Catcher::new(&member, Some(catch.clone()), keys.clone());
        // A catcher made before the session started holds what it found under the group key.
        // It goes when the session starts, so none of that is knocked afterwards.
        let started = state.now().progress.established > 0;
        let moved_on = |state: &PortalState| {
            !is_unlinked(state) || (state.progress.established > 0) != started
        };
        loop {
            tokio::select! {
                biased;
                _ = state.until(moved_on) => break,
                caught = catcher.catch() => match caught {
                    Ok(tunnel) => {
                        let (decided, settled) = oneshot::channel();
                        let found = (Tunnel::Caught(Box::new(tunnel)), Some(decided));
                        if tunnels.send(found).await.is_err() {
                            return;
                        }
                        tokio::select! {
                            biased;
                            _ = state.until(moved_on) => break,
                            _ = settled => {}
                        }
                    }
                    // The member retired.
                    Err(_) => return,
                },
            }
        }
    }
}

/// Why the pipe closes a tunnel over a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closed {
    /// Its `Hello` names another session.
    AnotherSession,
    /// The message broke Step 12, in this category.
    Broken(Failure),
}

/// A message outside Step 12's schema or rules.
const BROKEN: Closed = Closed::Broken(Failure::InvalidMessage);

/// What one tunnel's task tells the pipe.
enum Event {
    Frame(u64, Frame),
    /// The tunnel's body broke the schema: its frames stop.
    Malformed(u64),
    /// The tunnel failed: its frames stop.
    Down(u64),
    /// The peer ended its body on the tunnel.
    BodyEnded(u64),
}

/// Runs one tunnel: sets up its HTTP/3 request, then carries frames both ways until it closes.
/// A caught tunnel always ends by telling the pitcher, within the grace; a pitched one once its
/// connection has closed.
async fn run_tunnel(
    id: u64,
    tunnel: Tunnel,
    outgoing: mpsc::UnboundedReceiver<Frame>,
    events: mpsc::Sender<Event>,
    mut state: Observed<PortalState>,
) -> u64 {
    match tunnel {
        Tunnel::Caught(tunnel) => {
            carry_caught(id, &tunnel, outgoing, &events, &mut state).await;
            let _ = tokio::time::timeout(CLOSE_GRACE, tunnel.finish()).await;
        }
        Tunnel::Pitched(tunnel) => {
            let quic = tunnel.quic().clone();
            carry_pitched(id, *tunnel, outgoing, &events, &mut state).await;
            quic.closed().await;
        }
    }
    id
}

/// A caught tunnel's request, and its frames both ways. A tunnel still being set up when the
/// pipe stops finding is closed.
async fn carry_caught(
    id: u64,
    tunnel: &CatcherTunnel,
    outgoing: mpsc::UnboundedReceiver<Frame>,
    events: &mpsc::Sender<Event>,
    state: &mut Observed<PortalState>,
) {
    let quic = tunnel.quic();
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("https://{}/", quic.remote_address()))
        .body(())
        .expect("a request to the pitcher's address");
    let mut sender = tunnel.sender();
    let setup = async move {
        let Ok(stream) = sender.send_request(request).await else {
            return Ok(None);
        };
        let (send, mut receive) = stream.split();
        // The pitcher's answer shows its pipe holds the tunnel too.
        match receive.recv_response().await {
            Ok(response) if response.status() == StatusCode::OK => Ok(Some((send, receive))),
            Ok(_) => Err(()),
            Err(_) => Ok(None),
        }
    };
    let set_up = tokio::select! {
        set_up = setup => set_up,
        () = stops_finding(state) => Ok(None),
    };
    let (send, receive) = match set_up {
        Ok(Some(bodies)) => bodies,
        Ok(None) => return,
        Err(()) => {
            // Another answer breaks Step 12's schema.
            let _ = events.send(Event::Malformed(id)).await;
            quic.close(SEVERED.into(), b"request");
            return;
        }
    };
    let (clean, finished) = tokio::join!(
        read_frames(id, Receiving::Caught(receive), events),
        write_frames(Sending::Caught(send), outgoing),
    );
    if !(clean && finished) {
        quic.close(SEVERED.into(), b"lost");
    }
}

/// A pitched tunnel's request and its frames both ways. The pipe closes a tunnel whose request
/// does not come in time, as any that does not come to carry the session. The connection is
/// closed when it returns.
async fn carry_pitched(
    id: u64,
    mut tunnel: PitcherTunnel,
    outgoing: mpsc::UnboundedReceiver<Frame>,
    events: &mpsc::Sender<Event>,
    state: &mut Observed<PortalState>,
) {
    let quic = tunnel.quic().clone();
    let setup = async {
        let Some((request, stream)) = tunnel.next_request().await.ok().flatten() else {
            return Ok(None);
        };
        // The session's request, and no other.
        let uri = request.uri();
        if request.method() != Method::POST || uri.path() != "/" || uri.query().is_some() {
            return Err(());
        }
        let (mut send, receive) = stream.split();
        let accepted = Response::builder()
            .status(StatusCode::OK)
            .body(())
            .expect("a status alone makes a response");
        Ok(send
            .send_response(accepted)
            .await
            .ok()
            .map(|()| (send, receive)))
    };
    let set_up = tokio::select! {
        set_up = setup => set_up,
        () = stops_finding(state) => Ok(None),
    };
    let (send, receive) = match set_up {
        Ok(Some(bodies)) => bodies,
        Ok(None) => {
            quic.close(H3_NO_ERROR.into(), b"");
            return;
        }
        Err(()) => {
            // Another request breaks Step 12's schema.
            let _ = events.send(Event::Malformed(id)).await;
            quic.close(SEVERED.into(), b"request");
            return;
        }
    };
    let carry = async {
        let (clean, finished) = tokio::join!(
            read_frames(id, Receiving::Pitched(receive), events),
            write_frames(Sending::Pitched(send), outgoing),
        );
        let code = if clean && finished {
            H3_NO_ERROR
        } else {
            SEVERED
        };
        quic.close(code.into(), b"");
    };
    // Until it closes, h3 is driven. A second request on one tunnel breaks Step 12's schema.
    let serving = async {
        if let Ok(Some(_)) = tunnel.next_request().await {
            let _ = events.send(Event::Malformed(id)).await;
            quic.close(SEVERED.into(), b"request");
        }
        while let Ok(Some(_)) = tunnel.next_request().await {}
    };
    tokio::join!(carry, serving);
}

enum Receiving {
    Caught(h3::client::RequestStream<h3_quinn::RecvStream, Bytes>),
    Pitched(h3::server::RequestStream<h3_quinn::RecvStream, Bytes>),
}

enum Sending {
    Caught(h3::client::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>),
    Pitched(h3::server::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>),
}

/// Reads one tunnel's frames into the pipe. Returns whether the body ended cleanly; a tunnel
/// that fails is reported at once, so the pipe can move to another.
async fn read_frames(id: u64, mut receiving: Receiving, events: &mpsc::Sender<Event>) -> bool {
    let mut decoder = Decoder::default();
    let ended = loop {
        let chunk = match &mut receiving {
            Receiving::Caught(stream) => stream.recv_data().await.map(|chunk| chunk.map(copy)),
            Receiving::Pitched(stream) => stream.recv_data().await.map(|chunk| chunk.map(copy)),
        };
        match chunk {
            Ok(Some(chunk)) => match decoder.push(chunk) {
                Some(frames) => {
                    for frame in frames {
                        if events.send(Event::Frame(id, frame)).await.is_err() {
                            return false;
                        }
                    }
                }
                None => break Event::Malformed(id),
            },
            Ok(None) if decoder.buffer.is_empty() => break Event::BodyEnded(id),
            // The body ended inside a frame.
            Ok(None) => break Event::Malformed(id),
            Err(_) => break Event::Down(id),
        }
    };
    let clean = matches!(ended, Event::BodyEnded(_));
    let _ = events.send(ended).await;
    clean
}

fn copy(mut chunk: impl Buf) -> Bytes {
    chunk.copy_to_bytes(chunk.remaining())
}

/// Writes the pipe's frames to one tunnel until the pipe drops its sender, then ends this
/// side's body. Returns whether the body ended.
async fn write_frames(mut sending: Sending, mut outgoing: mpsc::UnboundedReceiver<Frame>) -> bool {
    while let Some(frame) = outgoing.recv().await {
        let sent = match &mut sending {
            Sending::Caught(stream) => stream.send_data(frame.encode()).await,
            Sending::Pitched(stream) => stream.send_data(frame.encode()).await,
        };
        if sent.is_err() {
            return false;
        }
    }
    match &mut sending {
        Sending::Caught(stream) => stream.finish().await.is_ok(),
        Sending::Pitched(stream) => stream.finish().await.is_ok(),
    }
}

/// One tunnel as the pipe sees it, from when the tunnel is handed to the pipe.
struct Link {
    /// The tunnel's two pins, which each side's `Hello` on it signs.
    pins: Pins,
    /// Whether this side is the tunnel's pitcher, which sends its first `Ack` only once the
    /// catcher's has arrived.
    pitched: bool,
    /// Where its frames go, sent once its request is set up; `None` once this side's body on
    /// it ends.
    out: Option<mpsc::UnboundedSender<Frame>>,
    /// The far side whose `Hello` verified on it.
    peer: Option<Peer>,
    /// This side accepted the peer.
    ours: bool,
    /// The peer accepted this side.
    theirs: bool,
    /// How far this side's stream has been sent on it.
    sent: u64,
    end_sent: bool,
    /// What a caught tunnel's catcher waits on before it knocks again: dropped once the tunnel
    /// is established, or with the link.
    decided: Option<oneshot::Sender<()>>,
    /// When it is closed unless it has come to carry the session: `handshake_budget_seconds`
    /// after its handshake.
    join_by: Instant,
}

impl Link {
    fn new(pins: Pins, pitched: bool, join_by: Instant, out: mpsc::UnboundedSender<Frame>) -> Self {
        Self {
            pins,
            pitched,
            join_by,
            out: Some(out),
            peer: None,
            ours: false,
            theirs: false,
            sent: 0,
            end_sent: false,
            decided: None,
        }
    }

    fn established(&self) -> bool {
        self.ours && self.theirs
    }

    fn send(&self, frame: Frame) {
        if let Some(out) = &self.out {
            let _ = out.send(frame);
        }
    }

    /// Ends this side's body once the frames already sent are written.
    fn fin(&mut self) {
        self.out = None;
    }
}

/// Moves the portal to `Ended` when the pipe's task ends, however it ends: with the outcome
/// it decided, or `Abandoned` if it was dropped first.
struct Ending(Arc<Cell<PortalState>>);

impl Drop for Ending {
    fn drop(&mut self) {
        let end = match self.0.now().status {
            PortalStatus::Stopping(end) => end,
            _ => End::Abandoned,
        };
        transition(&self.0, PortalStatus::Stopping(end));
        transition(&self.0, PortalStatus::Ended(end));
    }
}

/// One task makes every transition of the pipe, so each is valid.
fn transition(state: &Cell<PortalState>, status: PortalStatus) {
    let changed = state.transition(status, |_| {});
    debug_assert!(changed.is_ok(), "{changed:?}");
}

/// The session's state, owned by one task.
struct Pipe {
    /// This end's session key.
    key: SessionKey,
    state: Arc<Cell<PortalState>>,
    /// `rejoin_budget_seconds`: how long a pair may go without an established link. A closed
    /// portal lingers as long without progress.
    patience: Duration,
    /// `handshake_budget_seconds`: how long a tunnel may take, from its handshake, to carry the
    /// session.
    budget: Duration,
    /// `Find::within`: how long the pipe may take to find its first peer.
    find_within: Option<Duration>,
    /// Whether this side's `End` has been sent on any tunnel.
    end_sent: bool,
    /// The far side this side is paired with, and the `rejoin_key` the two share.
    peer: Option<(Peer, DiscoveryKey)>,
    /// The group key the `rejoin_key` is derived under.
    group_key: Zeroizing<[u8; 32]>,
    /// What the pipe advertises: its publication, and the `rejoin_key` every publication is
    /// sealed under from when the session starts.
    advert: Adverts,
    /// The keys the catcher opens under. Until the session starts: the group key, and the
    /// `rejoin_key` of each peer this side accepted, whose session may have started without
    /// this side knowing. From then: the session's `rejoin_key` alone.
    keys: Arc<Mutex<Keys>>,
    /// Whether a tunnel with the peer was ever established: the session has started.
    exchanged: bool,
    links: HashMap<u64, Link>,
    current: Option<u64>,
    /// The connection of every tunnel whose task runs, set up or not.
    connections: HashMap<u64, quinn::Connection>,
    /// This side's stream from `acked` to `written`, kept until acknowledged.
    outbound: BytesMut,
    /// Published as it changes; `tunnels` also numbers the tunnels.
    progress: Progress,
    /// How much of the peer's stream was acknowledged.
    acknowledged: u64,
    acknowledged_end: bool,
    /// An acknowledgement may have been lost: resend it.
    ack_due: bool,
    peer_end: Option<u64>,
    eof: bool,
    finished: bool,
}

impl Pipe {
    fn new(
        key: SessionKey,
        group_key: Zeroizing<[u8; 32]>,
        (advert, keys): (Adverts, Arc<Mutex<Keys>>),
        lifecycle: Lifecycle,
        state: Arc<Cell<PortalState>>,
    ) -> Self {
        Self {
            key,
            group_key,
            advert,
            keys,
            state,
            patience: Duration::from_secs(lifecycle.rejoin_budget_seconds),
            budget: Duration::from_secs(lifecycle.handshake_budget_seconds),
            find_within: None,
            end_sent: false,
            peer: None,
            exchanged: false,
            links: HashMap::new(),
            current: None,
            connections: HashMap::new(),
            outbound: BytesMut::new(),
            progress: Progress::default(),
            acknowledged: 0,
            acknowledged_end: false,
            ack_due: false,
            peer_end: None,
            eof: false,
            finished: false,
        }
    }

    async fn run(
        mut self,
        member: Arc<Member>,
        pitcher: Option<Arc<Pitcher>>,
        far: DuplexStream,
        mut found: mpsc::Receiver<Found>,
        mut severs: mpsc::UnboundedReceiver<oneshot::Sender<u64>>,
        (publisher, catching): (JoinHandle<Vec<Observed<PublicationState>>>, JoinHandle<()>),
    ) {
        let ending = Ending(self.state.clone());
        let mut state = self.state.observe();
        let (mut local_read, mut local_write) = tokio::io::split(far);
        let (events_out, mut events) = mpsc::channel(EVENTS);
        let mut tunnels = JoinSet::new();
        let mut linger_until = None;
        let mut last_moved = (0, 0, false);
        let mut rejoin_by = None;
        // When the pipe gives up on a first peer, if it was given a time to find one in.
        let find_by = self.find_within.map(|time| later(Instant::now(), time));
        let mut buffer = vec![0; DATA_LIMIT_BYTES];
        // At most one chunk of the peer's bytes waits for the application.
        let mut pending: Option<Bytes> = None;
        // Whether the application's half still takes the peer's bytes.
        let mut delivering = true;
        let mut waiting: Vec<oneshot::Sender<u64>> = Vec::new();
        let mut retired = std::pin::pin!(member.retired());
        let mut is_retired = false;

        let end = loop {
            // Published before pump sends anything and before any delivery.
            self.publish();
            let local = state.now().local;
            if local == Local::Aborted {
                break End::Abandoned;
            }
            // A request whose asker stopped waiting is dropped, not carried out later.
            waiting.retain(|reply| !reply.is_closed());
            if !waiting.is_empty() && self.has_link() {
                let severed = self.sever();
                for reply in waiting.drain(..) {
                    let _ = reply.send(severed);
                }
            }
            self.pump();
            let progress = self.progress;
            if self.peer_end == Some(progress.received) && !self.eof && pending.is_none() {
                self.eof = true;
                let _ = local_write.shutdown().await;
            }
            let has_link = self.has_link();
            if self.finished {
                // Published at once, so finding stops.
                self.publish();
                if tunnels.is_empty() && pending.is_none() {
                    break End::Delivered;
                }
            }
            if local >= Local::Closed
                && progress.local_ended
                && progress.written == 0
                && !self.exchanged
            {
                // Nothing to deliver, and no one to deliver it to.
                break End::Delivered;
            }
            // A closed pipe lingers while it makes progress: its patience starts at the close and
            // again with each byte acknowledged or received.
            let moved = (progress.acked, progress.received, progress.end_acked);
            if local == Local::Closed && (linger_until.is_none() || moved != last_moved) {
                linger_until = Some(later(Instant::now(), self.patience));
            }
            last_moved = moved;
            if self.exchanged && !self.finished && !has_link {
                if rejoin_by.is_none() {
                    rejoin_by = Some(later(Instant::now(), self.patience));
                }
            } else {
                rejoin_by = None;
            }
            if is_retired && !has_link && !self.finished {
                break self.unreachable(local, Lost::Retired);
            }
            let join_by = self.expire(Instant::now());
            let room = WINDOW - self.outbound.len();
            let take = room.min(DATA_LIMIT_BYTES);
            // The time to find a peer in runs out only for a session that has not started.
            let find_by = find_by.filter(|_| !self.exchanged);
            tokio::select! {
                biased;
                _ = state.until(|state| state.local > local) => {}
                () = or_never(linger_until.map(tokio::time::sleep_until)) => {
                    break if progress.end_acked { End::Delivered } else { End::Abandoned };
                }
                () = or_never(rejoin_by.or(find_by).map(tokio::time::sleep_until)) => {
                    let end = self.unreachable(local, Lost::Peer);
                    if end == End::Broken(Lost::Peer) {
                        self.state.fail(Failure::DeadlineExceeded);
                    }
                    break end;
                }
                () = or_never(join_by.map(tokio::time::sleep_until)) => {}
                () = &mut retired, if !is_retired => is_retired = true,
                Some(reply) = severs.recv() => waiting.push(reply),
                delivered = local_write.write(pending.as_deref().unwrap_or_default()),
                    if pending.is_some() =>
                {
                    match delivered {
                        Ok(length) if length > 0 => {
                            let chunk = pending.as_mut().expect("a pending chunk");
                            chunk.advance(length);
                            if chunk.is_empty() {
                                pending = None;
                            }
                        }
                        // The application closed its half.
                        _ => {
                            pending = None;
                            delivering = false;
                        }
                    }
                }
                Some(event) = events.recv(), if pending.is_none() => {
                    if let Some(bytes) = self.on_event(event)
                        && delivering
                    {
                        pending = Some(bytes);
                    }
                }
                Some(done) = tunnels.join_next(), if !tunnels.is_empty() => {
                    if let Ok(id) = done {
                        self.connections.remove(&id);
                        self.on_down(id);
                    }
                }
                Some((tunnel, decided)) = found.recv() => {
                    let id = self.progress.tunnels;
                    self.progress.tunnels += 1;
                    self.connections.insert(id, tunnel.quic().clone());
                    let (out, outgoing) = mpsc::unbounded_channel();
                    let pitched = matches!(tunnel, Tunnel::Pitched(_));
                    let join_by = later(tunnel.ready(), self.budget);
                    let mut link = Link::new(tunnel.pins(), pitched, join_by, out);
                    link.decided = decided;
                    link.send(Frame::Hello(self.key.hello(&link.pins)));
                    self.links.insert(id, link);
                    tunnels.spawn(run_tunnel(
                        id,
                        tunnel,
                        outgoing,
                        events_out.clone(),
                        self.state.observe(),
                    ));
                }
                read = local_read.read(&mut buffer[..take]),
                    if !progress.local_ended && take > 0 =>
                {
                    match read {
                        Ok(0) | Err(_) => self.progress.local_ended = true,
                        Ok(length) => {
                            self.outbound.put_slice(&buffer[..length]);
                            self.progress.written += length as u64;
                        }
                    }
                }
            }
        };

        // 1. The outcome, before the halves drop, so a broken pipe never reads as an end; with
        // it, finding stops.
        self.publish();
        transition(&self.state, PortalStatus::Stopping(end));
        // 2. Every tunnel still open closes, linked or not.
        for connection in self.connections.values() {
            connection.close(SEVERED.into(), b"ended");
        }
        self.links.clear();
        // 3. The application reads what is buffered, then the end (an error when broken), and
        // its writes fail.
        drop((local_read, local_write, pending));
        // 4. Tasks waiting to hand the pipe a tunnel or an event return.
        drop((found, events, events_out, severs, waiting));
        // 5. The finders stop with finding, so no publication is made after this.
        let _ = catching.await;
        let publications = publisher.await.unwrap_or_default();
        // 6. Every write any publication launched has its outcome, aborted or not: each obeys
        // its request deadline, so the writes in the final state add up.
        let written = async {
            for mut publication in publications {
                publication.settled().await;
            }
        };
        // 7 and 8. Every tunnel, then the pitcher, tells its peer within the grace, unless the
        // pipe is aborted.
        let told = async {
            let telling = async {
                while tunnels.join_next().await.is_some() {}
                if let Some(pitcher) = &pitcher {
                    let _ = tokio::time::timeout(CLOSE_GRACE, pitcher.wait_idle()).await;
                }
            };
            tokio::select! {
                () = telling => {}
                _ = state.until(|state| state.local == Local::Aborted) => {}
            }
        };
        tokio::join!(written, told);
        drop((tunnels, pitcher));
        // 9. Ended.
        drop(ending);
    }

    /// Publishes the pipe's progress, then its status, each only if it changed. A pipe that
    /// exchanged was linked, however briefly, so it leaves `Unpaired` only for `Linked`.
    fn publish(&mut self) {
        self.progress.peer_ended = self.peer_end == Some(self.progress.received);
        let progress = self.progress;
        self.state.update(|state| state.progress = progress);
        let status = if self.finished {
            PortalStatus::Finished
        } else if !self.exchanged {
            PortalStatus::Unpaired
        } else if self.has_link() {
            PortalStatus::Linked
        } else {
            PortalStatus::Rejoining
        };
        if self.exchanged && self.state.now().status == PortalStatus::Unpaired {
            transition(&self.state, PortalStatus::Linked);
        }
        transition(&self.state, status);
    }

    fn has_link(&self) -> bool {
        self.links.values().any(Link::established)
    }

    /// Closes every tunnel that has not come to carry the session by its time, and returns
    /// when the next is due.
    fn expire(&mut self, now: Instant) -> Option<Instant> {
        let overdue: Vec<u64> = self
            .links
            .iter()
            .filter(|(_, link)| !link.established() && link.join_by <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in overdue {
            self.state.fail(Failure::DeadlineExceeded);
            self.close(id, H3_NO_ERROR, b"");
        }
        self.links
            .values()
            .filter(|link| !link.established())
            .map(|link| link.join_by)
            .min()
    }

    /// How a pipe that can no longer reach its peer ends: a closed one whose every byte and end
    /// were acknowledged owed nothing more, as when its linger runs out; any other breaks.
    fn unreachable(&self, local: Local, lost: Lost) -> End {
        if local >= Local::Closed && self.progress.end_acked {
            End::Delivered
        } else {
            End::Broken(lost)
        }
    }

    fn sever(&mut self) -> u64 {
        let severed: Vec<u64> = self
            .links
            .iter()
            .filter(|(_, link)| link.established())
            .map(|(id, _)| *id)
            .collect();
        for id in &severed {
            self.close(*id, SEVERED, b"severed");
        }
        severed.len() as u64
    }

    /// Closes a tunnel with `code` and drops its link.
    fn close(&mut self, id: u64, code: u32, reason: &[u8]) {
        if let Some(connection) = self.connections.get(&id) {
            connection.close(code.into(), reason);
        }
        self.on_down(id);
    }

    /// Applies one tunnel event; returns the peer's new bytes to deliver.
    fn on_event(&mut self, event: Event) -> Option<Bytes> {
        match event {
            Event::Down(id) => self.on_down(id),
            Event::Malformed(id) => {
                self.state.fail(Failure::InvalidMessage);
                self.on_down(id);
            }
            // Step 12 ends a body only once each side has acknowledged the other's `End`. One
            // that ends before this side has seen that carries nothing more, so its tunnel
            // closes; the peer's last `Ack` may still be on its way on another tunnel, so it is
            // no failure.
            Event::BodyEnded(id) => {
                if !(self.progress.end_acked && self.acknowledged_end) {
                    self.close(id, SEVERED, b"ended");
                }
            }
            Event::Frame(id, frame) => match self.on_frame(id, frame) {
                Ok(bytes) => return bytes,
                // A tunnel that met another session is closed; that is no failure.
                Err(Closed::AnotherSession) => {
                    self.progress.refused += 1;
                    self.close(id, H3_NO_ERROR, b"another session");
                }
                // A peer that breaks the session loses the tunnel.
                Err(Closed::Broken(failure)) => {
                    self.state.fail(failure);
                    self.close(id, SEVERED, b"session");
                }
            },
        }
        None
    }

    fn on_frame(&mut self, id: u64, frame: Frame) -> Result<Option<Bytes>, Closed> {
        let Some(link) = self.links.get_mut(&id) else {
            return Ok(None);
        };
        match frame {
            Frame::Hello(hello) => {
                if link.peer.is_some() {
                    return Err(BROKEN);
                }
                // Only the holder of the key it names, at this tunnel's far side, made one that
                // opens.
                const UNAUTHORIZED: Closed = Closed::Broken(Failure::PeerNotAuthorized);
                let peer = self
                    .key
                    .open_hello(&link.pins, &hello)
                    .ok_or(UNAUTHORIZED)?;
                // `join`'s last check, before the peer is compared: the two agreement keys agree.
                let rejoin_key = self
                    .key
                    .rejoin_key(&peer, &self.group_key)
                    .ok_or(UNAUTHORIZED)?;
                match &self.peer {
                    Some((paired, _)) if *paired != peer => return Err(Closed::AnotherSession),
                    Some(_) => {}
                    None => self.peer = Some((peer, rejoin_key.clone())),
                }
                link.peer = Some(peer);
                link.ours = true;
                // The catcher answers at once; the pitcher, once the catcher's `Ack` arrives.
                if !self.exchanged {
                    let mut keys = self.keys.lock().expect("catcher key lock");
                    if link.pitched {
                        // A peer this side already looks for stays looked for while this
                        // tunnel is joined: the wait runs from when the last one closes.
                        for (key, expires) in &mut keys.others {
                            if *key == rejoin_key {
                                *expires = None;
                            }
                        }
                    } else {
                        // This side's `Ack` may start the peer's session before this side
                        // hears of it, so it looks for the peer under their key from now.
                        keys.others.retain(|(key, _)| *key != rejoin_key);
                        keys.others.push((rejoin_key, None));
                    }
                }
                if !link.pitched {
                    link.send(Frame::Ack {
                        received: self.progress.received,
                        ended: self.peer_end == Some(self.progress.received),
                    });
                }
                Ok(None)
            }
            Frame::Data(offset, bytes) => {
                if !link.established() || offset > self.progress.received {
                    return Err(BROKEN);
                }
                let skip = (self.progress.received - offset) as usize;
                if skip >= bytes.len() {
                    // Resent.
                    self.ack_due = true;
                    return Ok(None);
                }
                if self
                    .peer_end
                    .is_some_and(|end| offset + bytes.len() as u64 > end)
                {
                    return Err(BROKEN);
                }
                let fresh = bytes.slice(skip..);
                self.progress.received += fresh.len() as u64;
                Ok(Some(fresh))
            }
            Frame::Ack { received, ended } => {
                if !link.ours {
                    return Err(BROKEN);
                }
                let (first, pitched) = (!link.theirs, link.pitched);
                link.theirs = true;
                self.on_ack(received, ended)?;
                if first {
                    if pitched && let Some(link) = self.links.get(&id) {
                        link.send(Frame::Ack {
                            received: self.progress.received,
                            ended: self.peer_end == Some(self.progress.received),
                        });
                    }
                    self.establish(id);
                }
                Ok(None)
            }
            Frame::End(total) => {
                if !link.established()
                    || total < self.progress.received
                    || self.peer_end.is_some_and(|end| end != total)
                {
                    return Err(BROKEN);
                }
                self.peer_end = Some(total);
                self.ack_due = true;
                Ok(None)
            }
        }
    }

    fn on_ack(&mut self, received: u64, ended: bool) -> Result<(), Closed> {
        // `ended` says the peer holds this side's whole stream, which needs its `End`.
        let whole = self.end_sent && received == self.progress.written;
        if received > self.progress.written || (ended && !whole) {
            return Err(BROKEN);
        }
        if received > self.progress.acked {
            self.outbound
                .advance((received - self.progress.acked) as usize);
            self.progress.acked = received;
        }
        if ended {
            self.progress.end_acked = true;
        }
        Ok(())
    }

    fn establish(&mut self, id: u64) {
        if !self.exchanged
            && let Some((_, rejoin_key)) = &self.peer
        {
            // The session has started: from here it publishes and catches under its
            // `rejoin_key` alone.
            let mut advert = self.advert.lock().expect("advert lock");
            advert.key = Some(rejoin_key.clone());
            // What it published under the group key retires here, under the lock its publisher
            // publishes under: no round is sealed under the group key from now.
            drop(advert.publication.take());
            drop(advert);
            let mut keys = self.keys.lock().expect("catcher key lock");
            keys.group = false;
            keys.others = vec![(rejoin_key.clone(), None)];
        }
        self.exchanged = true;
        self.progress.established += 1;
        if let Some(link) = self.links.get_mut(&id) {
            link.sent = self.progress.acked;
            link.decided = None;
        }
        if self.current.is_none() {
            self.current = Some(id);
        }
    }

    fn on_down(&mut self, id: u64) {
        let link = self.links.remove(&id);
        if link.is_some_and(|link| link.established()) && !self.finished {
            self.progress.lost += 1;
        }
        if self.current == Some(id) {
            self.current = None;
        }
        self.release();
    }

    /// Frees a pipe paired only by hearing its peer, never exchanging a byte, once no tunnel is
    /// left where this side's acceptance may still be answered: with each one closed, no late
    /// answer can establish a second session, so every tunnel this side accepted is with the
    /// session it pairs with now.
    ///
    /// The peer may still have started the session on this side's `Ack`, so the catcher keeps
    /// their key for as long as that peer would look for this side.
    fn release(&mut self) {
        if self.exchanged || self.links.values().any(|link| link.ours) {
            return;
        }
        if let Some((_, rejoin_key)) = self.peer.take() {
            let expires = later(Instant::now(), self.patience);
            let mut keys = self.keys.lock().expect("catcher key lock");
            for (key, expiry) in &mut keys.others {
                if *key == rejoin_key {
                    *expiry = Some(expires);
                }
            }
        }
    }

    /// Sends what is due: this side's unsent bytes and end on the current tunnel, an
    /// acknowledgement of what arrived, and the ends of the bodies once everything has.
    fn pump(&mut self) {
        if self
            .current
            .is_none_or(|id| !self.links.get(&id).is_some_and(Link::established))
        {
            self.current = self
                .links
                .iter()
                .find(|(_, link)| link.established())
                .map(|(id, _)| *id);
            if let Some(link) = self.current.and_then(|id| self.links.get_mut(&id)) {
                link.sent = self.progress.acked;
                link.end_sent = false;
                // The last acknowledgement may have been lost with the old tunnel.
                self.ack_due = true;
            }
        }
        if let Some(link) = self.current.and_then(|id| self.links.get_mut(&id)) {
            link.sent = link.sent.max(self.progress.acked);
            while link.sent < self.progress.written {
                let start = (link.sent - self.progress.acked) as usize;
                let end = (start + DATA_LIMIT_BYTES).min(self.outbound.len());
                let bytes = Bytes::copy_from_slice(&self.outbound[start..end]);
                link.send(Frame::Data(link.sent, bytes));
                link.sent += (end - start) as u64;
            }
            if self.progress.local_ended && !link.end_sent {
                link.send(Frame::End(self.progress.written));
                link.end_sent = true;
                self.end_sent = true;
            }
            let ended = self.peer_end == Some(self.progress.received);
            if self.ack_due
                || self.progress.received > self.acknowledged
                || (ended && !self.acknowledged_end)
            {
                link.send(Frame::Ack {
                    received: self.progress.received,
                    ended,
                });
                self.acknowledged = self.progress.received;
                self.acknowledged_end = ended;
                self.ack_due = false;
            }
        }
        if self.progress.local_ended && self.progress.end_acked && self.acknowledged_end {
            self.finished = true;
            // Each established tunnel's body ends, the final acknowledgement repeated on it, so a
            // tunnel that came up late is not left waiting for the other side's end.
            for link in self.links.values_mut().filter(|link| link.established()) {
                link.send(Frame::Ack {
                    received: self.progress.received,
                    ended: true,
                });
                link.fin();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use portal_core::{
        manifest::{Manifest, Protocol},
        portal_key::GROUP_SECRET_BYTES,
    };

    use super::*;
    use crate::PortalKey;

    fn manifest() -> Manifest {
        Manifest::from_files(
            include_bytes!("../../communities/loopback.community"),
            include_bytes!("../../communities/loopback.hash"),
        )
        .unwrap()
    }

    fn protocol() -> Protocol {
        *manifest().protocol()
    }

    /// A member. Nothing serves its community's Dropspots: its writes and reads fail.
    fn member() -> Arc<Member> {
        let mut secret = [7; GROUP_SECRET_BYTES];
        let key = PortalKey::from_secret(manifest(), "test".to_owned(), &mut secret).unwrap();
        Member::from_key(key).unwrap()
    }

    /// `reached`'s output, or a failure that names `what` never came.
    async fn within<T>(what: &str, reached: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(30), reached)
            .await
            .unwrap_or_else(|_| panic!("never reached: {what}"))
    }

    /// Resolves once `holds`, which a task this test does not await brings about.
    async fn eventually(what: &str, holds: impl Fn() -> bool) {
        within(what, async {
            while !holds() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
    }

    fn key() -> SessionKey {
        SessionKey::generate(&protocol(), &mut OsEntropy).unwrap()
    }

    /// The pins of the test's tunnel `id`.
    fn pins(id: u64) -> Pins {
        Pins {
            catcher: [id as u8; 32],
            pitcher: [!(id as u8); 32],
        }
    }

    /// `key`'s `Hello` on tunnel `id`.
    fn hello(key: &SessionKey, id: u64) -> Frame {
        Frame::Hello(key.hello(&pins(id)))
    }

    const GROUP_KEY: [u8; 32] = [5; 32];

    /// A pipe handed `tunnels` tunnels it caught, numbered from 0, and what it sends on each.
    fn pipe(tunnels: u64) -> (Pipe, Vec<mpsc::UnboundedReceiver<Frame>>) {
        pipe_of(tunnels, false)
    }

    /// A pipe handed `tunnels` tunnels, all pitched or all caught, and what it sends on each.
    fn pipe_of(tunnels: u64, pitched: bool) -> (Pipe, Vec<mpsc::UnboundedReceiver<Frame>>) {
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let mut pipe = Pipe::new(
            key(),
            Zeroizing::new(GROUP_KEY),
            (Adverts::default(), Keys::group()),
            Lifecycle::from_ordered([0; 5]),
            state,
        );
        let sent = (0..tunnels)
            .map(|id| {
                let (out, sent) = mpsc::unbounded_channel();
                let far = later(Instant::now(), Duration::from_secs(3_600));
                pipe.links
                    .insert(id, Link::new(pins(id), pitched, far, out));
                sent
            })
            .collect();
        (pipe, sent)
    }

    const ACCEPTED: Frame = Frame::Ack {
        received: 0,
        ended: false,
    };

    /// The session key `pipe` is paired with.
    fn paired(pipe: &Pipe) -> Option<[u8; 32]> {
        pipe.peer.as_ref().map(|(peer, _)| peer.session)
    }

    #[test]
    fn frames_round_trip_across_any_chunking() {
        let frames = vec![
            Frame::Hello([7; HELLO_BYTES]),
            Frame::Data(9, Bytes::from_static(b"hello")),
            Frame::Data(0, Bytes::from(vec![3; DATA_LIMIT_BYTES])),
            Frame::Ack {
                received: 5,
                ended: true,
            },
            Frame::End(14),
        ];
        let body: Vec<u8> = frames.iter().flat_map(|frame| frame.encode()).collect();
        for size in [1, 3, 64, body.len()] {
            let mut decoder = Decoder::default();
            let mut decoded = Vec::new();
            for chunk in body.chunks(size) {
                decoded.extend(decoder.push(chunk).unwrap());
            }
            assert_eq!(decoded, frames, "chunks of {size}");
            assert!(decoder.buffer.is_empty());
        }
    }

    #[test]
    fn frames_outside_the_schema_are_refused() {
        let oversized = ((MAX_FRAME + 1) as u32).to_be_bytes();
        let empty = 0u32.to_be_bytes();
        let unknown = [0, 0, 0, 1, 9];
        // A session id alone, as a `Hello` was before it carried a signature.
        let mut bare_hello = vec![0, 0, 0, 33, HELLO];
        bare_hello.extend([1; 32]);
        let empty_data = [0, 0, 0, 9, DATA, 0, 0, 0, 0, 0, 0, 0, 0];
        let bad_ack = [0, 0, 0, 10, ACK, 0, 0, 0, 0, 0, 0, 0, 1, 2];
        for body in [
            &oversized[..],
            &empty,
            &unknown,
            &bare_hello,
            &empty_data,
            &bad_ack,
        ] {
            assert!(Decoder::default().push(body).is_none(), "{body:?}");
        }
    }

    #[tokio::test]
    async fn a_pipe_publishes_only_while_no_tunnel_carries_it() {
        let member = member();
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let listen = [SocketAddr::from((Ipv4Addr::LOCALHOST, 0))];
        let pitcher = Arc::new(Pitcher::bind(&member, &listen, None).unwrap());
        let advertise = pitcher.local_addresses().to_vec();
        let writes = sink(&state, |connection| &mut connection.writes);
        let publication = pitcher
            .publish_with(advertise.clone(), Some(writes.clone()), None)
            .unwrap();
        let mut first = publication.state();
        let (tunnels, _found) = mpsc::channel(EVENTS);
        let advert = Adverts::default();
        advert.lock().unwrap().publication = Some(publication);
        let publisher = tokio::spawn(publish_while_unlinked(
            member.clone(),
            pitcher,
            Published {
                addresses: advertise,
                writes,
                advert,
                state: state.clone(),
            },
            state.observe(),
            tunnels,
        ));
        let active = || member.publications.lock().unwrap().len();
        assert_eq!(active(), 1);

        // A tunnel carries the pipe: its publication retires.
        transition(&state, PortalStatus::Linked);
        let ended = within(
            "the first publication ended",
            first.until(|publication| publication.status != PublicationStatus::Active),
        )
        .await
        .unwrap();
        assert_eq!(ended.status, PublicationStatus::Retired);
        assert_eq!(active(), 0);

        // The tunnel is lost: a new publication emits its first round.
        let mut connection = state.observe();
        let rounds = connection.now().writes.rounds;
        transition(&state, PortalStatus::Rejoining);
        within(
            "a round of a new publication",
            connection.until(|connection| connection.writes.rounds > rounds),
        )
        .await
        .unwrap();
        assert_eq!(active(), 1);

        // Linked again, then finished: nothing is left published.
        transition(&state, PortalStatus::Linked);
        eventually("the second publication retired", || active() == 0).await;
        transition(&state, PortalStatus::Stopping(End::Abandoned));
        let publications = within("the publisher returned", publisher).await.unwrap();
        assert!(
            publications
                .iter()
                .all(|publication| publication.now().status == PublicationStatus::Retired)
        );
    }

    #[tokio::test]
    async fn a_pipe_polls_only_while_no_tunnel_carries_it() {
        let member = member();
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let catch = sink(&state, |connection| &mut connection.catch);
        let (tunnels, _found) = mpsc::channel(EVENTS);
        // A catcher and every task it runs hold the member, from when it is made until it has
        // stopped, so the member's holders show whether one is polling.
        let idle = Arc::strong_count(&member) + 1;
        let catching = tokio::spawn(catch_while_unlinked(
            member.clone(),
            catch,
            Keys::group(),
            state.observe(),
            tunnels,
        ));
        let holders = || Arc::strong_count(&member);

        eventually("an unpaired pipe polls", || holders() > idle).await;
        transition(&state, PortalStatus::Linked);
        eventually("a linked pipe has stopped polling", || holders() == idle).await;
        transition(&state, PortalStatus::Rejoining);
        eventually("a rejoining pipe polls again", || holders() > idle).await;
        transition(&state, PortalStatus::Stopping(End::Abandoned));
        within("the catching task returned", catching)
            .await
            .unwrap();
        eventually("an ended pipe holds nothing", || holders() == idle - 1).await;
    }

    #[tokio::test]
    async fn a_tunnel_joins_a_session_only_by_the_peers_signature_of_its_own_pins() {
        let (mut pipe, mut sent) = pipe(5);
        let mut state = pipe.state.observe();
        let (peer, member) = (key(), key());
        // The session starts with `peer` on tunnel 0.
        for frame in [hello(&peer, 0), ACCEPTED] {
            assert_eq!(pipe.on_event(Event::Frame(0, frame)), None);
        }
        assert!(pipe.links[&0].established());

        // The peer's `Hello` of tunnel 0, replayed on tunnel 1.
        let replayed = hello(&peer, 0);
        // The peer's key over another member's signature of tunnel 2's pins.
        let Frame::Hello(mut renamed) = hello(&member, 2) else {
            unreachable!()
        };
        renamed[..peer.public().len()].copy_from_slice(peer.public());
        // This side's own `Hello` of tunnel 3, sent back to it.
        let returned = Frame::Hello(pipe.key.hello(&pins(3)));
        for (id, frame) in [(1, replayed), (2, Frame::Hello(renamed)), (3, returned)] {
            assert_eq!(pipe.on_event(Event::Frame(id, frame)), None);
            assert!(!pipe.links.contains_key(&id), "tunnel {id} is cut");
            assert!(sent[id as usize].try_recv().is_err(), "nothing answers it");
        }

        // The peer's `Hello` of tunnel 4 joins it.
        for frame in [hello(&peer, 4), ACCEPTED] {
            assert_eq!(pipe.on_event(Event::Frame(4, frame)), None);
        }
        assert!(pipe.links[&4].established());
        assert_eq!(paired(&pipe), Some(*peer.public()));
        assert_eq!((pipe.progress.established, pipe.progress.refused), (2, 0));
        assert_eq!(
            state.wait_for_failure().await.ok(),
            Some(Failure::PeerNotAuthorized)
        );
    }

    /// What `pipe` publishes under in place of the group key, and what it catches under:
    /// whether the group key, and each other key with whether it expires.
    fn discovery(pipe: &Pipe) -> (Option<DiscoveryKey>, bool, Vec<(DiscoveryKey, bool)>) {
        let keys = pipe.keys.lock().unwrap();
        let others = keys
            .others
            .iter()
            .map(|(key, expires)| (key.clone(), expires.is_some()))
            .collect();
        let publishes_under = pipe.advert.lock().unwrap().key.clone();
        (publishes_under, keys.group, others)
    }

    #[test]
    fn a_session_finds_its_peer_under_their_own_key_once_it_starts() {
        let (mut pipe, _sent) = pipe(2);
        let (peer, member) = (key(), key());
        let shared = peer
            .rejoin_key(&pipe.key.public_keys(), &GROUP_KEY)
            .unwrap();

        // Paired, with nothing passed: it publishes under the group key, and catches under it
        // and under the key its peer would start the session with.
        pipe.on_event(Event::Frame(0, hello(&peer, 0)));
        assert_eq!(
            discovery(&pipe),
            (None, true, vec![(shared.clone(), false)])
        );
        // A tunnel is established: the session has started, and uses its own key alone.
        pipe.on_event(Event::Frame(0, ACCEPTED));
        let started = (Some(shared.clone()), false, vec![(shared, false)]);
        assert_eq!(discovery(&pipe), started);
        // Another member's `Hello` changes nothing.
        pipe.on_event(Event::Frame(1, hello(&member, 1)));
        assert_eq!(discovery(&pipe), started);
    }

    #[test]
    fn an_end_keeps_looking_for_a_peer_that_may_have_started_without_it() {
        let (mut pipe, _sent) = pipe(1);
        let peer = key();
        let shared = peer
            .rejoin_key(&pipe.key.public_keys(), &GROUP_KEY)
            .unwrap();
        // This end accepted the peer, and the tunnel was lost before the peer's answer came.
        // The peer may hold this side's `Ack`, and so have started.
        pipe.on_event(Event::Frame(0, hello(&peer, 0)));
        pipe.on_event(Event::Down(0));
        assert_eq!(paired(&pipe), None);
        // It is free to pair with anyone, and still catches under that peer's key for a while.
        assert_eq!(discovery(&pipe), (None, true, vec![(shared, true)]));
    }

    #[tokio::test]
    async fn a_session_that_starts_retires_what_it_published_under_the_group_key() {
        let member = member();
        let listen = [SocketAddr::from((Ipv4Addr::LOCALHOST, 0))];
        let pitcher = Pitcher::bind(&member, &listen, None).unwrap();
        let publication = pitcher
            .publish_with(pitcher.local_addresses().to_vec(), None, None)
            .unwrap();
        let published = publication.state();
        let (mut pipe, _sent) = pipe(1);
        pipe.advert.lock().unwrap().publication = Some(publication);
        let peer = key();

        // Joined, with no `Ack` yet: the session has not started, and its publication stands.
        pipe.on_event(Event::Frame(0, hello(&peer, 0)));
        assert_eq!(published.now().status, PublicationStatus::Active);
        // The `Ack` starts the session. By the time the pipe has taken it in, with no publisher
        // running at all, nothing is published under the group key.
        pipe.on_event(Event::Frame(0, ACCEPTED));
        assert_eq!(published.now().status, PublicationStatus::Retired);
        assert!(member.publications.lock().unwrap().is_empty());
        let advert = pipe.advert.lock().unwrap();
        assert!(advert.publication.is_none());
        assert!(
            advert.key.is_some(),
            "the next publication takes the rejoin key"
        );
    }

    #[test]
    fn every_ack_sent_before_the_start_leaves_the_end_looking_for_that_peer() {
        // The peer is heard first on a tunnel this side pitched, where this side sends no `Ack`
        // yet, and then on one it caught, where it does.
        let (mut pipe, mut sent) = pipe(2);
        pipe.links.get_mut(&0).unwrap().pitched = true;
        let peer = key();
        let shared = peer
            .rejoin_key(&pipe.key.public_keys(), &GROUP_KEY)
            .unwrap();

        pipe.on_event(Event::Frame(0, hello(&peer, 0)));
        assert!(sent[0].try_recv().is_err());
        assert_eq!(discovery(&pipe), (None, true, vec![]));
        pipe.on_event(Event::Frame(1, hello(&peer, 1)));
        assert_eq!(sent[1].try_recv().ok(), Some(ACCEPTED));
        assert_eq!(
            discovery(&pipe),
            (None, true, vec![(shared.clone(), false)])
        );
        // Both tunnels are lost before the peer answers: it may have started on that `Ack`.
        pipe.on_event(Event::Down(0));
        pipe.on_event(Event::Down(1));
        assert_eq!(paired(&pipe), None);
        assert_eq!(discovery(&pipe), (None, true, vec![(shared, true)]));
    }

    #[tokio::test]
    async fn a_tunnel_that_does_not_come_to_carry_the_session_in_time_is_closed() {
        let (mut pipe, _sent) = pipe(3);
        let mut state = pipe.state.observe();
        let peer = key();
        let now = Instant::now();
        let (due, later_on) = (now + Duration::from_secs(1), now + Duration::from_secs(5));
        // Tunnel 0 carries the session. Tunnel 1 is joined and waits for the peer's `Ack`, and
        // tunnel 2 has heard nothing.
        for frame in [hello(&peer, 0), ACCEPTED] {
            pipe.on_event(Event::Frame(0, frame));
        }
        pipe.on_event(Event::Frame(1, hello(&peer, 1)));
        for (id, join_by) in [(0, due), (1, due), (2, later_on)] {
            pipe.links.get_mut(&id).unwrap().join_by = join_by;
        }

        // Before its time nothing closes, and the next time due is named.
        assert_eq!(pipe.expire(now), Some(due));
        assert_eq!(pipe.links.len(), 3);
        // At its time the joined tunnel closes. The one that carries the session stays, and
        // the other is not yet due.
        assert_eq!(pipe.expire(due), Some(later_on));
        assert!(pipe.links.contains_key(&0) && !pipe.links.contains_key(&1));
        assert_eq!(
            state.wait_for_failure().await.ok(),
            Some(Failure::DeadlineExceeded)
        );
        assert_eq!(pipe.expire(later_on), None);
        assert_eq!(pipe.links.len(), 1);
    }

    #[test]
    fn a_caught_tunnels_catcher_hears_once_it_is_established_or_gone() {
        use oneshot::error::TryRecvError;

        let (mut pipe, _sent) = pipe(2);
        let peer = key();
        let mut settled: Vec<_> = (0..2)
            .map(|id| {
                let (decided, settled) = oneshot::channel();
                pipe.links.get_mut(&id).unwrap().decided = Some(decided);
                settled
            })
            .collect();

        // Joined, with the peer's `Ack` still to come: its catcher still waits.
        pipe.on_event(Event::Frame(0, hello(&peer, 0)));
        assert_eq!(settled[0].try_recv(), Err(TryRecvError::Empty));
        // Established: the catcher may knock again once the pipe has no tunnel.
        pipe.on_event(Event::Frame(0, ACCEPTED));
        assert_eq!(settled[0].try_recv(), Err(TryRecvError::Closed));
        // Gone before it was established: the catcher knocks again.
        assert_eq!(settled[1].try_recv(), Err(TryRecvError::Empty));
        pipe.on_event(Event::Down(1));
        assert_eq!(settled[1].try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn a_pitcher_acknowledges_only_once_its_catcher_has() {
        let peer = key();
        let shared = |pipe: &Pipe| {
            peer.rejoin_key(&pipe.key.public_keys(), &GROUP_KEY)
                .unwrap()
        };

        // The catcher answers the pitcher's `Hello` at once, and from then looks for a peer that
        // may start without it.
        let (mut caught, mut sent) = pipe_of(1, false);
        caught.on_event(Event::Frame(0, hello(&peer, 0)));
        assert_eq!(sent[0].try_recv().ok(), Some(ACCEPTED));
        let candidate = shared(&caught);
        assert_eq!(discovery(&caught), (None, true, vec![(candidate, false)]));

        // The pitcher says nothing to the catcher's `Hello`: no `Ack` of its own can start the
        // catcher's session before its own, so it has no one to look for yet.
        let (mut pitched, mut sent) = pipe_of(1, true);
        pitched.on_event(Event::Frame(0, hello(&peer, 0)));
        assert!(sent[0].try_recv().is_err());
        assert_eq!(discovery(&pitched), (None, true, vec![]));
        // The catcher's `Ack` starts the pitcher's session, and only then does it answer.
        pitched.on_event(Event::Frame(0, ACCEPTED));
        assert!(pitched.links[&0].established());
        assert_eq!(sent[0].try_recv().ok(), Some(ACCEPTED));
        let started = shared(&pitched);
        assert_eq!(
            discovery(&pitched),
            (Some(started.clone()), false, vec![(started, false)])
        );
    }

    #[tokio::test]
    async fn a_message_outside_the_rules_closes_its_tunnel() {
        let peer = key();
        let joined = || hello(&peer, 0);
        let data = |offset| Frame::Data(offset, Bytes::from_static(b"x"));
        // What reaches one tunnel, the last message breaking a rule of Step 12.
        let cases = [
            // The conversation, or its acknowledgement, before any `Hello`.
            vec![data(0)],
            vec![Frame::End(0)],
            vec![ACCEPTED],
            // A second `Hello`.
            vec![joined(), joined()],
            // `Data` before this side's `Ack` could arrive.
            vec![joined(), data(0)],
            // An `Ack` of bytes never sent, or of an end never sent.
            vec![
                joined(),
                Frame::Ack {
                    received: 1,
                    ended: false,
                },
            ],
            vec![
                joined(),
                Frame::Ack {
                    received: 0,
                    ended: true,
                },
            ],
            // `Data` that leaves a gap, or runs past the stream's end.
            vec![joined(), ACCEPTED, data(1)],
            vec![joined(), ACCEPTED, Frame::End(0), data(0)],
            // A stream whose length changes.
            vec![joined(), ACCEPTED, Frame::End(1), Frame::End(2)],
        ];
        for frames in cases {
            let (mut pipe, _sent) = pipe(1);
            let mut state = pipe.state.observe();
            let shown = format!("{frames:?}");
            for frame in frames {
                assert_eq!(pipe.on_event(Event::Frame(0, frame)), None, "{shown}");
            }
            assert!(pipe.links.is_empty(), "the tunnel is closed: {shown}");
            assert_eq!(
                state.wait_for_failure().await.ok(),
                Some(Failure::InvalidMessage),
                "{shown}"
            );
        }

        // A body that leaves the schema fails. One that ends before both `End`s are
        // acknowledged closes its tunnel with no failure: the peer's last `Ack` may be on
        // another tunnel.
        for (event, fails) in [(Event::Malformed(0), true), (Event::BodyEnded(0), false)] {
            let (mut pipe, _sent) = pipe(1);
            let state = pipe.state.observe();
            for frame in [joined(), ACCEPTED] {
                assert_eq!(pipe.on_event(Event::Frame(0, frame)), None);
            }
            assert_eq!(pipe.on_event(event), None);
            assert!(pipe.links.is_empty());
            let failures: Vec<_> = state
                .journal()
                .into_iter()
                .filter(|event| matches!(event, crate::Event::FailureOccurred(_)))
                .collect();
            let expected = fails.then_some(crate::Event::FailureOccurred(Failure::InvalidMessage));
            assert_eq!(failures, Vec::from_iter(expected));
        }
    }

    #[test]
    fn a_late_acceptance_never_establishes_a_second_session() {
        let (mut pipe, _sent) = pipe(3);
        let (x, y) = (key(), key());
        // X is heard on tunnels 0 and 1 and closes tunnel 0 on this side before anything was
        // exchanged; Y, heard on 2, is another session, so its tunnel is closed, and its
        // acceptance, already on its way, lands nowhere; X's answer on 1 comes last.
        for event in [
            Event::Frame(0, hello(&x, 0)),
            Event::Frame(1, hello(&x, 1)),
            Event::Down(0),
            Event::Frame(2, hello(&y, 2)),
            Event::Frame(2, ACCEPTED),
            Event::Frame(1, ACCEPTED),
        ] {
            assert_eq!(pipe.on_event(event), None);
        }
        assert!(
            !pipe.links.contains_key(&2),
            "another session's tunnel is closed"
        );
        assert_eq!(pipe.progress.refused, 1);
        let established: Vec<_> = pipe
            .links
            .values()
            .filter(|link| link.established())
            .map(|link| link.peer.map(|peer| peer.session))
            .collect();
        assert_eq!(established, [Some(*x.public())]);
        assert_eq!(paired(&pipe), Some(*x.public()));
    }

    #[test]
    fn a_pairing_whose_answer_can_no_longer_come_is_freed() {
        let (mut pipe, _sent) = pipe(3);
        let (x, y) = (key(), key());
        // X is heard on tunnels 0 and 1 and closes both before it answers on either, so nothing
        // can still establish with X, and Y pairs.
        for event in [
            Event::Frame(0, hello(&x, 0)),
            Event::Frame(1, hello(&x, 1)),
            Event::Down(0),
            Event::Down(1),
            Event::Frame(2, hello(&y, 2)),
            Event::Frame(2, ACCEPTED),
        ] {
            assert_eq!(pipe.on_event(event), None);
        }
        assert_eq!(paired(&pipe), Some(*y.public()));
        assert!(pipe.links[&2].established());
    }
}
