// SPDX-License-Identifier: BUSL-1.1
//! A `Portal` is one side of a session (Step 12), and the session carries streams that either
//! side opens. Every tunnel its pitcher or catcher makes carries the session's control request,
//! and once it carries the session, one request for each of its streams:
//!
//! - `Hello`, on the control request, joins a tunnel to the session. One that does not verify,
//!   or that names another session, closes its tunnel. A portal pairs with the first key that
//!   joins and answers it with `Ready`: the tunnel's catcher at once, its pitcher once the
//!   catcher's `Ready` has arrived, so a pitcher's session never starts after its catcher's. The
//!   first `Ready` each way establishes the tunnel. From then the pair is for life, so bytes
//!   never mix between members; until then, a pair can be released (`Pipe::release`).
//! - Each stream is its own request, which the tunnel's catcher opens for every stream that is
//!   not done for it, and for any the pitcher asks for with `Open`. Bytes travel as `Data` at their offset
//!   on the current tunnel and are acknowledged with `Ack` once the application has read them.
//!   The writer keeps what is unacknowledged and sends it again on the next tunnel if one fails;
//!   the reader drops what it already has. `End` gives a half's length, and `Reset` ends a
//!   stream at once.
//! - A portal is at the Dropspots only while no tunnel carries it, as Step 12 lets it be:
//!   it polls, and publishes where its `Surface` can be reached, until it is `Linked`, then
//!   retires its publication and stops polling, and starts again when its last established
//!   tunnel is lost. Once a tunnel was established the session has started: what it published
//!   under the group key retires at that moment, and from then it publishes and polls under its
//!   `rejoin_key`, so only its peer finds it.
//! - A side ends a stream's bodies once the stream is done for it, and the control bodies once
//!   each side has heard the other's `Finish`, every stream the peer's `Finish` counts has
//!   arrived, and every stream is done, so a tunnel closes knowing nothing is in flight either
//!   way.
//!
//! `design/what-a-pass-visits.md` says how it finds what is to be sent.

use std::{
    collections::{BTreeSet, HashMap, hash_map::Entry},
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use http::{Method, Request as HttpRequest, Response, StatusCode};
use portal_core::{
    extensions::Extensions,
    failure::Failure,
    knock::Pins,
    manifest::{Host, Lifecycle, Manifest},
    session::{DATA_LIMIT_BYTES, HELLO_BYTES, Peer, SessionKey},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::Instant,
};
use zeroize::Zeroizing;

use crate::{
    CatchTelemetry, Catcher, CatcherTunnel, Error, Member, OsEntropy, PitchTelemetry, Pitcher,
    PitcherTunnel, PortalKey, Publication, PublicationState, PublicationStatus, WriteTelemetry,
    book::{Book, Broken, Done, Live, Sent, Stream},
    catcher::Keys,
    pitcher::DiscoveryKey,
    platform::{later, or_never},
    state::{Cell, Component, Contract, Counts, Observed, Sink, Status, Unreachable},
    stream::{Opener, PortalStream, StreamId, Streams},
    tunnel::H3_NO_ERROR,
};

/// The longest frame: a kind, an offset, and a full `Data` payload.
const MAX_FRAME: usize = 1 + 8 + DATA_LIMIT_BYTES;
/// Tunnel events waiting for the pipe; past it, tunnels stop reading and QUIC's flow control
/// holds the peer back.
const EVENTS: usize = 64;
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
const READY: u8 = 4;
const OPEN: u8 = 5;
const FINISH: u8 = 6;
const RESET: u8 = 7;

/// One message of Step 12's conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    /// Step 12's `Hello`: the sender's session key, and its signature of this tunnel's pins.
    Hello([u8; HELLO_BYTES]),
    /// A stream's bytes at an offset.
    Data(u64, Bytes),
    /// The sender has taken this much of the peer's half of a stream, and its end when `ended`.
    Ack { received: u64, ended: bool },
    /// The sender's half of a stream ends after this many bytes.
    End(u64),
    /// The tunnel carries the session from the sender's side.
    Ready,
    /// The pitcher asks for the request of this stream.
    Open(Wire),
    /// The sender opens no more streams, having opened `opened`, and holds the peer's
    /// `Finish` when `heard`.
    Finish { heard: bool, opened: u64 },
    /// The sender ended the stream, with its application's code.
    Reset(u64),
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
            Self::Ready => body.put_u8(READY),
            Self::Open(wire) => {
                body.put_u8(OPEN);
                body.put_u8(u8::from(wire.by_catcher));
                body.put_u64(wire.number);
            }
            Self::Finish { heard, opened } => {
                body.put_u8(FINISH);
                body.put_u8(u8::from(*heard));
                body.put_u64(*opened);
            }
            Self::Reset(code) => {
                body.put_u8(RESET);
                body.put_u64(*code);
            }
        }
        let mut frame = BytesMut::with_capacity(4 + body.len());
        frame.put_u32(body.len() as u32);
        frame.put(body);
        frame.freeze()
    }

    /// The frame `body` holds, accepting only the schema.
    fn decode(mut body: Bytes) -> Option<Self> {
        let flag = |byte: u8| match byte {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let kind = body.try_get_u8().ok()?;
        let frame = match (kind, body.len()) {
            (HELLO, HELLO_BYTES) => Self::Hello(body[..].try_into().ok()?),
            (DATA, length) if length > 8 => Self::Data(body.get_u64(), body),
            (ACK, 9) => {
                let received = body.get_u64();
                let ended = flag(body.get_u8())?;
                Self::Ack { received, ended }
            }
            (END, 8) => Self::End(body.get_u64()),
            (READY, 0) => Self::Ready,
            (OPEN, 9) => {
                let by_catcher = flag(body.get_u8())?;
                Self::Open(Wire {
                    by_catcher,
                    number: body.get_u64(),
                })
            }
            (FINISH, 9) => {
                let heard = flag(body.get_u8())?;
                Self::Finish {
                    heard,
                    opened: body.get_u64(),
                }
            }
            (RESET, 8) => Self::Reset(body.get_u64()),
            _ => return None,
        };
        Some(frame)
    }

    /// Whether it belongs on the control request rather than a stream's.
    fn is_control(&self) -> bool {
        matches!(
            self,
            Self::Hello(_) | Self::Ready | Self::Open(_) | Self::Finish { .. }
        )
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

/// A stream as one tunnel names it: by whether the tunnel's catcher opened it, and its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Wire {
    by_catcher: bool,
    number: u64,
}

impl Wire {
    /// How a tunnel names `id`, where this side is the tunnel's pitcher when `pitched`.
    fn of(id: StreamId, pitched: bool) -> Self {
        Self {
            by_catcher: (id.opener == Opener::Local) != pitched,
            number: id.number,
        }
    }

    /// The stream this names, where this side is the tunnel's pitcher when `pitched`.
    fn id(self, pitched: bool) -> StreamId {
        let opener = if self.by_catcher != pitched {
            Opener::Local
        } else {
            Opener::Peer
        };
        StreamId {
            opener,
            number: self.number,
        }
    }

    /// The stream's request path: `/c/n` or `/p/n`.
    fn path(self) -> String {
        let side = if self.by_catcher { 'c' } else { 'p' };
        format!("/{side}/{}", self.number)
    }

    /// The stream a request path names, accepting only the canonical form.
    fn parse(path: &str) -> Option<Self> {
        let (side, number) = path.strip_prefix('/')?.split_once('/')?;
        let by_catcher = match side {
            "c" => true,
            "p" => false,
            _ => return None,
        };
        let canonical = number
            .as_bytes()
            .first()
            .is_some_and(|byte| (b'1'..=b'9').contains(byte))
            && number.bytes().all(|byte| byte.is_ascii_digit());
        let number = number.parse().ok().filter(|_| canonical)?;
        Some(Self { by_catcher, number })
    }
}

/// How far the application has closed its side of the session. It only moves up: `close` and
/// `abort` raise it to their own level, so any interleaving of them gives the highest.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Local {
    #[default]
    Open,
    /// `close`, or the handle dropped: the session opens and takes no more streams, and keeps
    /// finding its peer until its streams are done.
    Closed,
    /// `abort`.
    Aborted,
}

/// How a session ended, decided once from this side's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Each side heard the other's `Finish`, and every stream is done: every byte this side
    /// wrote on a stream it did not reset, and its end, reached the peer's application, which
    /// read them. A session closed before any link was established, having opened no stream,
    /// had nothing to deliver, and is `Delivered` too, as is one closed whose every half
    /// arrived when its patience ran out.
    Delivered,
    /// Aborted, closed with a half unacknowledged when patience ran out, or undecided when the
    /// pipe's task was dropped.
    Abandoned,
    /// The session broke before it finished: the pair went `rejoin_budget_seconds` without an
    /// established link. Reads and writes fail.
    Broken,
}

/// Where a session is, from its own evidence.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PortalStatus {
    /// No link has carried the session yet: finding its peer, until it is closed.
    #[default]
    Unpaired,
    /// A link with its peer carries the session: nothing is published and no Dropspot is read.
    Linked,
    /// The session started, and every link is lost: finding the peer again, for
    /// `rejoin_budget_seconds`.
    Rejoining,
    /// Each side heard the other's `Finish` and every stream is done: no more finding.
    Finished,
    /// The outcome, decided once and before its effect.
    Stopping(End),
    /// Torn down: publishing and catching have stopped, every launched write has its outcome,
    /// and every tunnel was closed. Unless the session was aborted, teardown also joined every
    /// tunnel's task and gave each peer a grace to be told; any task left is aborted.
    Ended(End),
}

impl PortalStatus {
    /// Whether the session still looks for its peer whenever no tunnel carries it.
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

/// A portal's state: its status, its own verbs, the session's progress, and the counters of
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
    /// How the session ended, once it has.
    pub fn ended(&self) -> Option<End> {
        match self.status {
            PortalStatus::Ended(end) => Some(end),
            _ => None,
        }
    }
}

/// The session's own fields of a portal's state.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Tunnels handed to the pipe, in either role.
    pub tunnels: u64,
    /// Tunnels that came to carry the session. The session has started once there is one.
    pub established: u64,
    /// Tunnels this side closed because their `Hello` named another session.
    pub refused: u64,
    /// Established links that went down before the session finished.
    pub lost: u64,
    /// Streams this side opened.
    pub opened: u64,
    /// Streams the peer opened that arrived.
    pub arrived: u64,
    /// Streams done for this side, reset ones included.
    pub done: u64,
    /// Bytes the application wrote, over every stream.
    pub written: u64,
    /// Bytes of those the peer acknowledged.
    pub acked: u64,
    /// Bytes this side holds unacknowledged across its streams, as `session_window_bytes`
    /// counts them. A reset drops a stream's unacknowledged bytes, so this falls by them while
    /// `written - acked` does not.
    pub unacked: u64,
    /// Bytes of the peer's that arrived, over every stream.
    pub received: u64,
    /// This side's application closed the session, so it says `Finish`.
    pub finish_sent: bool,
    /// The peer's `Finish` arrived.
    pub peer_finished: bool,
}

impl Progress {
    /// Whether the session has started: a tunnel with the peer came to carry it.
    fn started(&self) -> bool {
        self.established > 0
    }
}

impl Observed<PortalState> {
    /// Waits until the session has started: a link with its peer came to carry it (Step 12), so
    /// bytes written now reach the peer. It resolves at once if the session started already,
    /// whatever it is doing now.
    ///
    /// A portal looks for its first peer until it is closed: nothing bounds this wait. An
    /// application that will not wait forever closes or aborts the portal when its own deadline
    /// passes, and this then says how the session ended.
    pub async fn started(&self) -> Result<(), NotStarted> {
        let mut observed = self.clone();
        observed
            .until(|state| state.progress.started())
            .await
            .map(|_| ())
            .map_err(|Unreachable(state)| NotStarted(state.ended().unwrap_or(End::Abandoned)))
    }

    /// Waits until the session has ended, and says how. A session whose task is gone before it
    /// decided is `Abandoned`.
    pub async fn ended(&self) -> End {
        self.clone()
            .settled()
            .await
            .ended()
            .unwrap_or(End::Abandoned)
    }
}

/// A session that ended before it started, and how it ended: `Delivered` if it was closed with
/// nothing to deliver, `Abandoned` if it was aborted or gave up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotStarted(pub End);

impl std::fmt::Display for NotStarted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the session ended before it started: {:?}",
            self.0
        )
    }
}

impl std::error::Error for NotStarted {}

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

/// A portal: one side of a session with another member of the group, whichever tunnels carry
/// it. Either side opens streams on it, and takes the ones the other side opened. `close`,
/// `abort`, and dropping it are synchronous; `state` shows how the session ends.
pub struct Portal {
    /// The member it was opened as, which holds the group's key.
    member: Arc<Member>,
    streams: Arc<Streams>,
    state: Arc<Cell<PortalState>>,
    addresses: Vec<SocketAddr>,
    severs: mpsc::UnboundedSender<oneshot::Sender<u64>>,
}

/// Where a portal can be reached: the addresses it accepts knocks at, which it publishes
/// (Step 10). It is composed from parts: `listen` binds and publishes, `advertise` publishes
/// other addresses in place of those bound, and `none` is a portal that can be reached nowhere,
/// which publishes nothing and finds its peer only by polling.
#[derive(Debug, Clone, Default)]
pub struct Surface {
    /// Where it binds a socket to read knocks.
    listen: Vec<SocketAddr>,
    /// What it publishes in place of the bound addresses; those when empty.
    advertise: Vec<SocketAddr>,
}

impl Surface {
    /// A portal that can be reached nowhere: it publishes nothing, and finds its peer only by
    /// polling the Dropspots.
    pub fn none() -> Self {
        Self::default()
    }

    /// Read knocks at sockets bound at `addresses`, and publish where they were bound. A port of
    /// 0 is given one by the system; `Portal::listening_at` says which. An unspecified address,
    /// such as `0.0.0.0`, listens on every address of the host, and publishes the ones this host
    /// sends from toward the community's Dropspots of that family, since its peers reach those
    /// Dropspots too; `open` fails with `InvalidState` if no route leads to one.
    pub fn listen(addresses: &[SocketAddr]) -> Self {
        Self {
            listen: addresses.to_vec(),
            advertise: Vec::new(),
        }
    }

    /// Publish `addresses`, where knocks reach a listening address, in place of the listening
    /// addresses: a portal behind a forwarded port publishes its public one. It changes nothing
    /// on a surface with nowhere to listen.
    pub fn advertise(mut self, addresses: &[SocketAddr]) -> Self {
        self.advertise = addresses.to_vec();
        self
    }

    /// Whether the portal can be reached anywhere.
    fn is_none(&self) -> bool {
        self.listen.is_empty()
    }
}

impl Member {
    /// Opens a session that finds its peer for as long as no tunnel carries it: it polls the
    /// Dropspots, and publishes where `surface` says it can be reached. It returns at once,
    /// before any peer is found; `Observed::started` waits for that. Streams can be opened and
    /// written at once; their bytes leave once a peer is found.
    pub fn open(self: &Arc<Self>, surface: Surface) -> Result<Portal, Error> {
        self.open_finding(surface, true)
    }

    /// Where a portal listening at `bound` is reached: each bound address, and in place of an
    /// unspecified one, every local address this host sends from toward the community's
    /// Dropspots of its family, at the port it was bound. Those are the addresses its peers, which
    /// reach the same Dropspots, most likely reach it at too.
    fn reachable_at(&self, bound: &[SocketAddr]) -> Result<Vec<SocketAddr>, Error> {
        let settings = self.key.manifest().settings();
        let port = settings.community.well_known_port;
        let mut reachable = Vec::new();
        for address in bound {
            if !address.ip().is_unspecified() {
                reachable.push(*address);
                continue;
            }
            let before = reachable.len();
            for dropspot in &settings.dropspots {
                let toward = match (&dropspot.host, address) {
                    (Host::Ipv4(ip), SocketAddr::V4(_)) => SocketAddr::from((*ip, port)),
                    (Host::Ipv6(ip), SocketAddr::V6(_)) => SocketAddr::from((*ip, port)),
                    _ => continue,
                };
                if let Ok(ip) = self.net.source_toward(toward) {
                    let local = SocketAddr::new(ip, address.port());
                    if !reachable.contains(&local) {
                        reachable.push(local);
                    }
                }
            }
            if reachable.len() == before {
                return Err(Error::new(
                    Failure::InvalidState,
                    format!(
                        "listening at {address}, but no route leads from this host to a Dropspot \
                         of the community on that address family: listen at an address, or \
                         advertise where knocks arrive"
                    ),
                ));
            }
        }
        Ok(reachable)
    }

    /// As `open`, polling only if `catch`: a test's session that finds no one.
    pub(crate) fn open_finding(
        self: &Arc<Self>,
        surface: Surface,
        catch: bool,
    ) -> Result<Portal, Error> {
        tokio::runtime::Handle::try_current().map_err(|_| {
            Error::new(
                Failure::InvalidState,
                "a portal runs its session on Tokio tasks: open it within a Tokio runtime",
            )
        })?;
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let session = SessionKey::generate(&self.parameters.protocol, &mut OsEntropy)
            .map_err(|_| Error::new(Failure::InvalidState, "secure entropy unavailable"))?;
        let settings = self.key.manifest().settings();
        let streams = Streams::new(settings.session);
        let (advert, keys) = (Adverts::default(), Keys::group());
        let group_key = Zeroizing::new(*self.key.group_key());
        let discovery = (advert.clone(), keys.clone());
        let pipe = Pipe::new(
            session,
            group_key,
            discovery,
            settings.lifecycle,
            (state.clone(), streams.clone()),
        );
        let (tunnels, found) = mpsc::channel(EVENTS);

        // The pitching part: sockets, a publication, and the task that keeps one.
        let mut addresses = Vec::new();
        let pitch = (!surface.is_none()).then_some((surface.listen, surface.advertise));
        let (pitcher, publisher) = match pitch {
            Some((listen, advertise)) => {
                let pitcher = Pitcher::bind(
                    self,
                    &listen,
                    Some(sink(&state, |connection| &mut connection.pitch)),
                )?;
                addresses = pitcher.local_addresses().to_vec();
                let advertise = if advertise.is_empty() {
                    self.reachable_at(&addresses)?
                } else {
                    advertise
                };
                if advertise
                    .iter()
                    .any(|address| address.ip().is_unspecified())
                {
                    return Err(Error::new(
                        Failure::InvalidMessage,
                        "an unspecified address cannot be advertised; advertise where knocks arrive",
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
        let catching = if catch {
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

        let (severs, orders) = mpsc::unbounded_channel();
        let finders = (publisher, catching);
        tokio::spawn(pipe.run(pitcher, found, orders, finders));
        Ok(Portal {
            member: self.clone(),
            streams,
            state,
            addresses,
            severs,
        })
    }
}

impl Portal {
    /// Opens a session with another member of `key`'s group, which the portal holds for its
    /// life. It polls the Dropspots, and publishes where `surface` says it can be reached; when
    /// both members find each other, every link either makes carries the one session (Step 12).
    ///
    /// It returns at once, before any peer is found: `Observed::started` waits for that, and
    /// streams can be opened and written meanwhile, their bytes leaving once the peer is found.
    /// It looks for its first peer until it is closed, with no limit of its own: an application
    /// that will not wait forever closes or aborts it when its own deadline passes.
    ///
    /// It runs its session on tasks of its own, so it must be opened within a Tokio runtime,
    /// and fails with `InvalidState` outside one. The runtime must keep running for the session
    /// to go on.
    ///
    /// ```no_run
    /// # use portal::{Portal, Surface};
    /// # use tokio::io::AsyncWriteExt;
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// let key = portal::turn("portal.key")?;
    /// let portal = Portal::open(key, Surface::listen(&["192.0.2.10:7000".parse()?]))?;
    /// let state = portal.state();
    /// state.started().await?; // once a link with the peer carries the session
    /// let mut stream = portal.open_stream().await?;
    /// stream.write_all(b"hello").await?;
    /// let theirs = portal.accept_stream().await; // the next stream the peer opened
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(key: PortalKey, surface: Surface) -> Result<Self, Error> {
        Member::from_key(key).open(surface)
    }

    /// Opens a stream to the peer. It waits only while this side holds `stream_limit` streams
    /// of its own open, and fails once the session is closed or has opened `stream_total`. The
    /// peer takes it with `accept_stream` once the stream's first request reaches it.
    pub async fn open_stream(&self) -> io::Result<PortalStream> {
        self.streams.open().await
    }

    /// The next stream the peer opened, or `None` once no more can come: the session is closed
    /// or has ended, or the peer closed its side and every stream it opened has been taken.
    pub async fn accept_stream(&self) -> Option<PortalStream> {
        self.streams.accept().await
    }

    /// The community the portal's group belongs to: its manifest, whose settings, such as the
    /// `[session]` table, and whose extensions, such as the contract Portal Contracts reads, every
    /// member shares and its community hash covers. It is no secret.
    pub fn manifest(&self) -> &Manifest {
        self.member.key.manifest()
    }

    /// The group's extensions, which every member's `portal.key` carries and its `group_key`
    /// covers: what an extension layer agreed on for this group alone, when it was minted, apart
    /// from the community's (`manifest().extensions()`). A diagnostic shows no secret value of
    /// them.
    pub fn group_extensions(&self) -> &Extensions {
        self.member.key.group_extensions()
    }

    /// The session's state: its status and telemetry now, its history, and its two events,
    /// `started` and `ended`, to wait on. The handle is the portal's to clone and keep, though
    /// the portal itself is handed on or dropped.
    pub fn state(&self) -> Observed<PortalState> {
        self.state.observe()
    }

    /// The addresses the portal reads knocks at, with the ports it was given: none if its
    /// surface is `Surface::none()`. What it publishes is these, or what its surface advertises.
    pub fn listening_at(&self) -> &[SocketAddr] {
        &self.addresses
    }

    /// Closes the session: it opens no more streams, resets the peer's that it has not taken,
    /// and says `Finish`. Streams already open carry on until they are done, or the session
    /// ends without them (`End`); a stream the application still holds keeps the session from
    /// giving up on it while it is idle. Dropping the portal closes it. Idempotent.
    pub fn close(&self) {
        self.raise(Local::Closed);
        self.streams.close();
    }

    /// Abandons the session: every tunnel closes now, and bytes not yet delivered are lost.
    /// Idempotent; it also cuts a closing session's grace short.
    pub fn abort(&self) {
        self.raise(Local::Aborted);
        self.streams.close();
    }

    /// Once the session has an established link, closes every established link, as a lost path
    /// would, so a test can show the session finds its peer again and loses nothing. Returns how
    /// many it closed, or 0 if the session ended first.
    #[doc(hidden)]
    pub async fn sever_tunnels(&self) -> u64 {
        let (reply, severed) = oneshot::channel();
        if self.severs.send(reply).is_err() {
            return 0;
        }
        severed.await.unwrap_or(0)
    }

    /// Moves `local` up to `target`, unless the session has ended.
    fn raise(&self, target: Local) {
        self.state
            .update(|state| state.local = state.local.max(target));
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.close();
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
                tunnel = catcher.catch() => {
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

/// What one tunnel's task tells the pipe. A frame comes from the control request, or from the
/// request of the stream its `Wire` names.
enum Event {
    Frame(u64, Option<Wire>, Frame),
    /// The catcher opened a stream's request on a tunnel this side pitched; its frames go to
    /// the sender.
    Request(u64, Wire, mpsc::UnboundedSender<Frame>),
    /// A body on the tunnel broke the schema: its frames stop.
    Malformed(u64),
    /// The tunnel failed: its frames stop.
    Down(u64),
    /// The peer ended a body on the tunnel.
    BodyEnded,
}

/// A stream request the pipe has the catcher's side of a tunnel open, and the frames it sends.
type Opening = (Wire, mpsc::UnboundedReceiver<Frame>);

/// Runs one tunnel: sets up its control request, then carries frames both ways on it and on its
/// stream requests until it closes. A caught tunnel always ends by telling the pitcher, within
/// the grace; a pitched one once its connection has closed.
async fn run_tunnel(
    id: u64,
    tunnel: Tunnel,
    control: mpsc::UnboundedReceiver<Frame>,
    opens: mpsc::UnboundedReceiver<Opening>,
    events: mpsc::Sender<Event>,
    mut state: Observed<PortalState>,
) -> u64 {
    match tunnel {
        Tunnel::Caught(tunnel) => {
            let clean = carry_caught(id, &tunnel, control, opens, events, &mut state).await;
            let closed = Instant::now();
            tunnel.close();
            let endpoint = tunnel.endpoint.clone();
            let _ = tokio::time::timeout(CLOSE_GRACE, endpoint.wait_idle()).await;
            // A tunnel cut short keeps its socket for the whole grace: the close may have been
            // lost, and a packet the pitcher still sends is then answered, so it learns of the
            // close at once rather than when its connection goes idle.
            if !clean {
                tokio::time::sleep_until(closed + CLOSE_GRACE).await;
            }
            drop(tunnel);
        }
        Tunnel::Pitched(tunnel) => {
            let quic = tunnel.quic().clone();
            carry_pitched(id, *tunnel, control, events, &mut state).await;
            quic.closed().await;
        }
    }
    id
}

/// A caught tunnel's control request, the stream requests the pipe opens, and their frames both
/// ways. A tunnel still being set up when the pipe stops finding is closed.
async fn carry_caught(
    id: u64,
    tunnel: &CatcherTunnel,
    control: mpsc::UnboundedReceiver<Frame>,
    mut opens: mpsc::UnboundedReceiver<Opening>,
    events: mpsc::Sender<Event>,
    state: &mut Observed<PortalState>,
) -> bool {
    let quic = tunnel.quic();
    let request = HttpRequest::builder()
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
        Ok(None) => return false,
        Err(()) => {
            // Another answer breaks Step 12's schema.
            let _ = events.send(Event::Malformed(id)).await;
            quic.close(SEVERED.into(), b"request");
            return false;
        }
    };
    let carried = async {
        tokio::join!(
            read_frames(id, None, Receiving::Caught(receive), &events),
            write_frames(Sending::Caught(send), control),
        )
    };
    tokio::pin!(carried);
    let mut requests = JoinSet::new();
    let (mut control_clean, mut clean) = (None, true);
    loop {
        if control_clean.is_some() && requests.is_empty() {
            break;
        }
        tokio::select! {
            (read, wrote) = &mut carried, if control_clean.is_none() => {
                control_clean = Some(read && wrote);
            }
            Some((wire, outgoing)) = opens.recv() => {
                requests.spawn(carry_caught_request(
                    id,
                    tunnel.sender(),
                    quic.remote_address(),
                    wire,
                    outgoing,
                    events.clone(),
                ));
            }
            Some(done) = requests.join_next(), if !requests.is_empty() => {
                clean &= done.unwrap_or(false);
            }
        }
    }
    let clean = clean && control_clean == Some(true);
    if !clean {
        quic.close(SEVERED.into(), b"lost");
    }
    clean
}

/// One stream's request on a caught tunnel, and its frames both ways. Returns whether both
/// bodies ended cleanly.
async fn carry_caught_request(
    id: u64,
    mut sender: crate::SendRequest,
    address: SocketAddr,
    wire: Wire,
    outgoing: mpsc::UnboundedReceiver<Frame>,
    events: mpsc::Sender<Event>,
) -> bool {
    let request = HttpRequest::builder()
        .method(Method::POST)
        .uri(format!("https://{address}{}", wire.path()))
        .body(())
        .expect("a request to the pitcher's address");
    let Ok(stream) = sender.send_request(request).await else {
        let _ = events.send(Event::Down(id)).await;
        return false;
    };
    let (send, mut receive) = stream.split();
    match receive.recv_response().await {
        Ok(response) if response.status() == StatusCode::OK => {}
        Ok(_) => {
            let _ = events.send(Event::Malformed(id)).await;
            return false;
        }
        Err(_) => {
            let _ = events.send(Event::Down(id)).await;
            return false;
        }
    }
    let (read, wrote) = tokio::join!(
        read_frames(id, Some(wire), Receiving::Caught(receive), &events),
        write_frames(Sending::Caught(send), outgoing),
    );
    read && wrote
}

/// A pitched tunnel's control request and its stream requests, and their frames both ways. The
/// pipe closes a tunnel whose request does not come in time, as any that does not come to carry
/// the session. The connection is closed when it returns.
async fn carry_pitched(
    id: u64,
    mut tunnel: PitcherTunnel,
    control: mpsc::UnboundedReceiver<Frame>,
    events: mpsc::Sender<Event>,
    state: &mut Observed<PortalState>,
) {
    let quic = tunnel.quic().clone();
    let setup = async {
        let Some((request, stream)) = tunnel.next_request().await.ok().flatten() else {
            return Ok(None);
        };
        // The control request comes first.
        let uri = request.uri();
        if request.method() != Method::POST || uri.path() != "/" || uri.query().is_some() {
            return Err(());
        }
        let (mut send, receive) = stream.split();
        Ok(send
            .send_response(accepted())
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
    // Until it closes, h3 is driven here, and each request it accepts is handed on.
    let (arrivals, mut arrived) = mpsc::unbounded_channel();
    let serving = async {
        while let Ok(Some(request)) = tunnel.next_request().await {
            if arrivals.send(request).is_err() {
                break;
            }
        }
    };
    let handling = async {
        let carried = async {
            tokio::join!(
                read_frames(id, None, Receiving::Pitched(receive), &events),
                write_frames(Sending::Pitched(send), control),
            )
        };
        tokio::pin!(carried);
        let mut requests = JoinSet::new();
        let (mut control_clean, mut clean) = (None, true);
        loop {
            if control_clean.is_some() && requests.is_empty() {
                break;
            }
            tokio::select! {
                (read, wrote) = &mut carried, if control_clean.is_none() => {
                    control_clean = Some(read && wrote);
                }
                Some((request, stream)) = arrived.recv() => {
                    // A stream's request, by its path, and no other.
                    let uri = request.uri();
                    let wire = (request.method() == Method::POST && uri.query().is_none())
                        .then(|| Wire::parse(uri.path()))
                        .flatten();
                    let Some(wire) = wire else {
                        let _ = events.send(Event::Malformed(id)).await;
                        clean = false;
                        break;
                    };
                    let (mut send, receive) = stream.split();
                    if send.send_response(accepted()).await.is_err() {
                        let _ = events.send(Event::Down(id)).await;
                        clean = false;
                        break;
                    }
                    let (out, outgoing) = mpsc::unbounded_channel();
                    if events.send(Event::Request(id, wire, out)).await.is_err() {
                        clean = false;
                        break;
                    }
                    let events = events.clone();
                    requests.spawn(async move {
                        let (read, wrote) = tokio::join!(
                            read_frames(id, Some(wire), Receiving::Pitched(receive), &events),
                            write_frames(Sending::Pitched(send), outgoing),
                        );
                        read && wrote
                    });
                }
                Some(done) = requests.join_next(), if !requests.is_empty() => {
                    clean &= done.unwrap_or(false);
                }
            }
        }
        let code = if clean && control_clean == Some(true) {
            H3_NO_ERROR
        } else {
            SEVERED
        };
        quic.close(code.into(), b"");
    };
    tokio::join!(serving, handling);
}

/// The pitcher's answer to each request it takes.
fn accepted() -> Response<()> {
    Response::builder()
        .status(StatusCode::OK)
        .body(())
        .expect("a status alone makes a response")
}

enum Receiving {
    Caught(h3::client::RequestStream<h3_quinn::RecvStream, Bytes>),
    Pitched(h3::server::RequestStream<h3_quinn::RecvStream, Bytes>),
}

enum Sending {
    Caught(h3::client::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>),
    Pitched(h3::server::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>),
}

/// Reads one body's frames into the pipe. Returns whether the body ended cleanly; a tunnel that
/// fails is reported at once, so the pipe can move to another.
async fn read_frames(
    id: u64,
    wire: Option<Wire>,
    mut receiving: Receiving,
    events: &mpsc::Sender<Event>,
) -> bool {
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
                        if events.send(Event::Frame(id, wire, frame)).await.is_err() {
                            return false;
                        }
                    }
                }
                None => break Event::Malformed(id),
            },
            Ok(None) if decoder.buffer.is_empty() => break Event::BodyEnded,
            // The body ended inside a frame.
            Ok(None) => break Event::Malformed(id),
            Err(_) => break Event::Down(id),
        }
    };
    let clean = matches!(ended, Event::BodyEnded);
    let _ = events.send(ended).await;
    clean
}

fn copy(mut chunk: impl Buf) -> Bytes {
    chunk.copy_to_bytes(chunk.remaining())
}

/// Writes the pipe's frames to one body until the pipe drops its sender, then ends the body.
/// Returns whether the body ended.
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

/// Where a tunnel is in Step 12's table, short of closed: a closed tunnel has no `Link`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carriage {
    /// Its handshake completed, and the session's peer has not said `Hello` on it.
    Ready,
    /// `join` joined it: the peer's `Hello` on it verified.
    Joined,
    /// The peer's `Ready` arrived on it: it carries the session.
    Carrying,
}

/// One stream's request on one tunnel, as the pipe sees it.
struct Request {
    /// Where its frames go. This side's body on it ends as the request is dropped.
    out: mpsc::UnboundedSender<Frame>,
    /// How far this side's half has been sent on it.
    sent: u64,
    end_sent: bool,
    reset_sent: bool,
    /// The last `Ack` sent on it.
    said: Option<(u64, bool)>,
}

impl Request {
    fn new(out: mpsc::UnboundedSender<Frame>) -> Self {
        Self {
            out,
            sent: 0,
            end_sent: false,
            reset_sent: false,
            said: None,
        }
    }

    fn send(&self, frame: Frame) {
        let _ = self.out.send(frame);
    }

    /// Sends what a live stream has yet to say on it: an acknowledgement, and, on the `current`
    /// tunnel, this side's half.
    fn serve(&mut self, live: &Live, current: bool) -> Sent {
        let mut sent = Sent::default();
        // Every request says each change, so a peer that sends on another tunnel hears it too.
        let saying = live.to_say();
        if self.said != Some(saying) {
            let (received, ended) = saying;
            self.send(Frame::Ack { received, ended });
            self.said = Some(saying);
            sent.acknowledged = Some(saying);
        }
        if !current {
            return sent;
        }
        let (acked, unacked) = live.unacked();
        self.sent = self.sent.max(acked);
        for part in unacked[(self.sent - acked) as usize..].chunks(DATA_LIMIT_BYTES) {
            self.send(Frame::Data(self.sent, Bytes::copy_from_slice(part)));
            self.sent += part.len() as u64;
        }
        if live.ended() && !self.end_sent {
            self.send(Frame::End(live.written()));
            self.end_sent = true;
            sent.end = true;
        }
        sent
    }
}

/// How far a stream's request on a tunnel is.
enum Carried {
    /// This side asked for it with `Open`, on a tunnel it pitched.
    Asked,
    Open(Request),
    /// This side's body on it has ended. It is kept so that a second request is refused.
    Ended,
}

/// One tunnel as the pipe sees it, from when the tunnel is handed to the pipe.
struct Link {
    /// The tunnel's two pins, which each side's `Hello` on it signs.
    pins: Pins,
    /// Whether this side is the tunnel's pitcher, which sends its `Ready` only once the
    /// catcher's has arrived, and asks for its streams' requests with `Open`.
    pitched: bool,
    /// Where its control frames go; `None` once this side's control body on it ends.
    out: Option<mpsc::UnboundedSender<Frame>>,
    /// Where the stream requests this side opens go, on a tunnel it caught.
    opens: Option<mpsc::UnboundedSender<Opening>>,
    /// Every tunnel past `Ready` is with the session's one peer: a pair is released only once
    /// none is.
    state: Carriage,
    /// How far each stream's request on it is, for those that have come to need one.
    streams: HashMap<StreamId, Carried>,
    /// Whether a pass has gone through every stream since it came to carry the session.
    caught_up: bool,
    /// The `heard` of the last `Finish` this side sent on it.
    finish_said: Option<bool>,
    /// What a caught tunnel's catcher waits on before it knocks again: dropped once the tunnel
    /// is established, or with the link.
    decided: Option<oneshot::Sender<()>>,
    /// When it is closed unless it has come to carry the session: `handshake_budget_seconds`
    /// after its handshake.
    join_by: Instant,
}

impl Link {
    fn new(
        pins: Pins,
        pitched: bool,
        join_by: Instant,
        out: mpsc::UnboundedSender<Frame>,
        opens: Option<mpsc::UnboundedSender<Opening>>,
    ) -> Self {
        Self {
            pins,
            pitched,
            join_by,
            out: Some(out),
            opens,
            state: Carriage::Ready,
            streams: HashMap::new(),
            caught_up: false,
            finish_said: None,
            decided: None,
        }
    }

    fn established(&self) -> bool {
        self.state == Carriage::Carrying
    }

    /// Whether `id` has had a request on it.
    fn has_request(&self, id: &StreamId) -> bool {
        let carried = self.streams.get(id);
        matches!(carried, Some(Carried::Open(_) | Carried::Ended))
    }

    fn send(&self, frame: Frame) {
        if let Some(out) = &self.out {
            let _ = out.send(frame);
        }
    }

    /// Opens `id`'s request on a tunnel this side caught.
    fn open(&mut self, id: StreamId) {
        let (out, outgoing) = mpsc::unbounded_channel();
        if let Some(opens) = &self.opens {
            let _ = opens.send((Wire::of(id, self.pitched), outgoing));
        }
        self.streams.insert(id, Carried::Open(Request::new(out)));
    }

    /// Ends this side's control body once the frames already sent are written.
    fn fin(&mut self) {
        self.out = None;
    }
}

/// Moves the portal to `Ended` when the pipe's task ends, however it ends: with the outcome
/// it decided, or `Abandoned` if it was dropped first.
struct Ending(Arc<Cell<PortalState>>, Arc<Streams>);

impl Drop for Ending {
    fn drop(&mut self) {
        let end = match self.0.now().status {
            PortalStatus::Stopping(end) => end,
            _ => End::Abandoned,
        };
        transition(&self.0, PortalStatus::Stopping(end));
        let mut book = self.1.lock();
        if book.outcome().is_none() {
            book.end(end);
        }
        drop(book);
        transition(&self.0, PortalStatus::Ended(end));
    }
}

/// One task makes every transition of the pipe, so each is valid.
fn transition(state: &Cell<PortalState>, status: PortalStatus) {
    let changed = state.transition(status, |_| {});
    debug_assert!(changed.is_ok(), "{changed:?}");
}

/// The session's state, owned by one task, with its streams in the book it shares with the
/// application.
struct Pipe {
    /// This end's session key.
    key: SessionKey,
    state: Arc<Cell<PortalState>>,
    streams: Arc<Streams>,
    /// `rejoin_budget_seconds`: how long a pair may go without an established link. A closed
    /// session lingers as long without progress.
    patience: Duration,
    /// `handshake_budget_seconds`: how long a tunnel may take, from its handshake, to carry the
    /// session.
    budget: Duration,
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
    links: HashMap<u64, Link>,
    current: Option<u64>,
    /// The connection of every tunnel whose task runs, set up or not.
    connections: HashMap<u64, quinn::Connection>,
    /// Published as it changes; `tunnels` also numbers the tunnels.
    progress: Progress,
    /// The peer's `Finish` said it holds this side's.
    peer_heard: bool,
    /// This side has sent `Finish` on some tunnel.
    finish_sent: bool,
    finished: bool,
    /// How many streams its passes have gone through.
    #[cfg(test)]
    visited: usize,
}

impl Pipe {
    fn new(
        key: SessionKey,
        group_key: Zeroizing<[u8; 32]>,
        (advert, keys): (Adverts, Arc<Mutex<Keys>>),
        lifecycle: Lifecycle,
        (state, streams): (Arc<Cell<PortalState>>, Arc<Streams>),
    ) -> Self {
        Self {
            key,
            group_key,
            advert,
            keys,
            state,
            streams,
            patience: Duration::from_secs(lifecycle.rejoin_budget_seconds),
            budget: Duration::from_secs(lifecycle.handshake_budget_seconds),
            peer: None,
            links: HashMap::new(),
            current: None,
            connections: HashMap::new(),
            progress: Progress::default(),
            peer_heard: false,
            finish_sent: false,
            finished: false,
            #[cfg(test)]
            visited: 0,
        }
    }

    async fn run(
        mut self,
        pitcher: Option<Arc<Pitcher>>,
        mut found: mpsc::Receiver<Found>,
        mut severs: mpsc::UnboundedReceiver<oneshot::Sender<u64>>,
        (publisher, catching): (JoinHandle<Vec<Observed<PublicationState>>>, JoinHandle<()>),
    ) {
        let ending = Ending(self.state.clone(), self.streams.clone());
        let streams = self.streams.clone();
        let mut state = self.state.observe();
        let (events_out, mut events) = mpsc::channel(EVENTS);
        let mut tunnels = JoinSet::new();
        let mut linger_until = None;
        let mut last_moved = (0, 0, 0);
        let mut rejoin_by = None;
        let mut waiting: Vec<oneshot::Sender<u64>> = Vec::new();

        let end = loop {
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
            // Published after pump has sent what is due.
            self.pump();
            self.publish();
            let progress = self.progress;
            let has_link = self.has_link();
            let (delivered, opened, held) = {
                let book = streams.lock();
                (book.delivered(), book.opened, book.held())
            };
            if self.finished && tunnels.is_empty() {
                break End::Delivered;
            }
            if local >= Local::Closed && opened == 0 && !progress.started() {
                // Nothing to deliver, and no one to deliver it to.
                break End::Delivered;
            }
            // A closed session lingers while it makes progress: its patience starts once the
            // application holds no stream, and again with each byte acknowledged or received,
            // and each stream done. A stream the application still holds keeps it open.
            let moved = (progress.acked, progress.received, progress.done);
            if local != Local::Closed || held {
                linger_until = None;
            } else if linger_until.is_none() || moved != last_moved {
                linger_until = Some(later(Instant::now(), self.patience));
            }
            last_moved = moved;
            if progress.started() && !self.finished && !has_link {
                if rejoin_by.is_none() {
                    rejoin_by = Some(later(Instant::now(), self.patience));
                }
            } else {
                rejoin_by = None;
            }
            let join_by = self.expire(Instant::now());
            tokio::select! {
                biased;
                _ = state.until(|state| state.local > local) => {}
                () = or_never(linger_until.map(tokio::time::sleep_until)) => {
                    break if delivered { End::Delivered } else { End::Abandoned };
                }
                () = or_never(rejoin_by.map(tokio::time::sleep_until)) => {
                    // A closed session whose every half arrived owed nothing more, as when its
                    // linger runs out; any other breaks.
                    if local >= Local::Closed && delivered {
                        break End::Delivered;
                    }
                    self.state.fail(Failure::DeadlineExceeded);
                    break End::Broken;
                }
                () = or_never(join_by.map(tokio::time::sleep_until)) => {}
                Some(reply) = severs.recv() => waiting.push(reply),
                () = streams.notify.notified() => {}
                Some(event) = events.recv() => self.on_event(event),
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
                    let (out, control) = mpsc::unbounded_channel();
                    let (opens, opening) = mpsc::unbounded_channel();
                    let pitched = matches!(tunnel, Tunnel::Pitched(_));
                    let join_by = later(tunnel.ready(), self.budget);
                    let mut link = Link::new(
                        tunnel.pins(),
                        pitched,
                        join_by,
                        out,
                        (!pitched).then_some(opens),
                    );
                    link.decided = decided;
                    link.send(Frame::Hello(self.key.hello(&link.pins)));
                    self.links.insert(id, link);
                    tunnels.spawn(run_tunnel(
                        id,
                        tunnel,
                        control,
                        opening,
                        events_out.clone(),
                        self.state.observe(),
                    ));
                }
            }
        };

        // 1. The outcome, before the handles see the end, so a broken session never reads as
        // an end; with it, finding stops.
        self.publish();
        transition(&self.state, PortalStatus::Stopping(end));
        streams.lock().end(end);
        // 2. Every tunnel still open closes, linked or not.
        for connection in self.connections.values() {
            connection.close(SEVERED.into(), b"ended");
        }
        self.links.clear();
        // 3. Tasks waiting to hand the pipe a tunnel or an event return.
        drop((found, events, events_out, severs, waiting));
        // 4. The finders stop with finding, so no publication is made after this.
        let _ = catching.await;
        let publications = publisher.await.unwrap_or_default();
        // 5. Every write any publication launched has its outcome, aborted or not: each obeys
        // its request deadline, so the writes in the final state add up.
        let written = async {
            for mut publication in publications {
                publication.settled().await;
            }
        };
        // 6 and 7. Every tunnel, then the pitcher, tells its peer within the grace, unless the
        // session is aborted.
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
        // 8. Ended.
        drop(ending);
    }

    /// Publishes the session's progress, then its status, each only if it changed. A session
    /// that started was linked, however briefly, so it leaves `Unpaired` only for `Linked`.
    fn publish(&mut self) {
        {
            let book = self.streams.lock();
            self.progress.opened = book.opened;
            self.progress.arrived = book.arrived;
            self.progress.done = book.done_total();
            self.progress.written = book.written;
            self.progress.acked = book.acked;
            self.progress.unacked = book.unacked;
            self.progress.received = book.received;
            self.progress.finish_sent = book.closed();
            self.progress.peer_finished = book.peer_opened().is_some();
        }
        let progress = self.progress;
        self.state.update(|state| state.progress = progress);
        let status = if self.finished {
            PortalStatus::Finished
        } else if !progress.started() {
            PortalStatus::Unpaired
        } else if self.has_link() {
            PortalStatus::Linked
        } else {
            PortalStatus::Rejoining
        };
        if progress.started() && self.state.now().status == PortalStatus::Unpaired {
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

    /// Applies one tunnel event.
    fn on_event(&mut self, event: Event) {
        let (id, applied) = match event {
            // A tunnel that lost one request, or that broke the schema, is closed whole: its
            // other bodies would wait on it for good, and the peer could not tell.
            Event::Down(id) => {
                self.close(id, SEVERED, b"lost");
                return;
            }
            Event::Malformed(id) => {
                self.state.fail(Failure::InvalidMessage);
                self.close(id, SEVERED, b"message");
                return;
            }
            // A body ends only once its stream is done for the peer, or its session finished:
            // whatever it carried has arrived, and the tunnel carries on until this side's
            // bodies end too.
            Event::BodyEnded => return,
            Event::Request(id, wire, out) => (id, self.on_request(id, wire, out)),
            Event::Frame(id, None, frame) => (id, self.on_control(id, frame)),
            Event::Frame(id, Some(wire), frame) => (id, self.on_stream(id, wire, frame)),
        };
        match applied {
            Ok(()) => {}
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
        }
    }

    /// A stream's request on a tunnel this side pitched: the stream must be one the peer may
    /// open, or one of this side's.
    fn on_request(
        &mut self,
        id: u64,
        wire: Wire,
        out: mpsc::UnboundedSender<Frame>,
    ) -> Result<(), Closed> {
        let Some(link) = self.links.get_mut(&id) else {
            return Ok(());
        };
        let stream = wire.id(link.pitched);
        if !link.established() || link.has_request(&stream) {
            return Err(BROKEN);
        }
        let mut book = self.streams.lock();
        if !book.named(stream) {
            return Err(BROKEN);
        }
        book.visit(stream);
        drop(book);
        link.streams
            .insert(stream, Carried::Open(Request::new(out)));
        Ok(())
    }

    fn on_control(&mut self, id: u64, frame: Frame) -> Result<(), Closed> {
        let Some(link) = self.links.get_mut(&id) else {
            return Ok(());
        };
        match frame {
            Frame::Hello(hello) => {
                if link.state != Carriage::Ready {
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
                link.state = Carriage::Joined;
                // The catcher answers at once; the pitcher, once the catcher's `Ready` arrives.
                if !self.progress.started() {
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
                        // This side's `Ready` may start the peer's session before this side
                        // hears of it, so it looks for the peer under their key from now.
                        keys.others.retain(|(key, _)| *key != rejoin_key);
                        keys.others.push((rejoin_key, None));
                    }
                }
                if !link.pitched {
                    link.send(Frame::Ready);
                }
                Ok(())
            }
            Frame::Ready => {
                if link.state != Carriage::Joined {
                    return Err(BROKEN);
                }
                link.state = Carriage::Carrying;
                if link.pitched {
                    link.send(Frame::Ready);
                }
                self.establish(id);
                Ok(())
            }
            Frame::Open(wire) => {
                // Only a tunnel's pitcher asks for a request.
                if !link.established() || link.pitched {
                    return Err(BROKEN);
                }
                let stream = wire.id(link.pitched);
                let mut book = self.streams.lock();
                // It can be a stream of this side's that it never opened, or one of the peer's that
                // its limits refuse.
                if !book.named(stream) {
                    return Err(BROKEN);
                }
                if !link.has_request(&stream) {
                    book.visit(stream);
                    link.open(stream);
                }
                Ok(())
            }
            Frame::Finish { heard, opened } => {
                if !link.established() {
                    return Err(BROKEN);
                }
                let mut book = self.streams.lock();
                // The peer cannot hold a `Finish` this side never sent, change how many streams
                // it opened, or have opened fewer than have arrived.
                if (heard && !self.finish_sent)
                    || book.peer_opened().is_some_and(|said| said != opened)
                    || book.peer_highest > opened
                {
                    return Err(BROKEN);
                }
                book.finish_heard(opened);
                self.peer_heard |= heard;
                Ok(())
            }
            Frame::Data(..) | Frame::Ack { .. } | Frame::End(_) | Frame::Reset(_) => Err(BROKEN),
        }
    }

    fn on_stream(&mut self, id: u64, wire: Wire, frame: Frame) -> Result<(), Closed> {
        if frame.is_control() {
            return Err(BROKEN);
        }
        let Some(link) = self.links.get(&id) else {
            return Ok(());
        };
        let stream = wire.id(link.pitched);
        let mut book = self.streams.lock();
        let book = &mut *book;
        let window = book.limits.stream_window_bytes;
        // One that is not live has nothing more to take: its request is answered with what ended it.
        let heard = match frame {
            Frame::Data(offset, bytes) => {
                book.change(stream, |live| live.data(offset, &bytes, window))
            }
            Frame::Ack { received, ended } => book.acknowledged(stream, received, ended),
            Frame::End(total) => book.change(stream, |live| live.end(total)),
            Frame::Reset(code) => {
                book.peer_reset(stream, code);
                None
            }
            Frame::Hello(_) | Frame::Ready | Frame::Open(_) | Frame::Finish { .. } => {
                return Err(BROKEN);
            }
        };
        heard.unwrap_or(Ok(())).map_err(|Broken| BROKEN)
    }

    fn establish(&mut self, id: u64) {
        if !self.progress.started()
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
        self.progress.established += 1;
        if let Some(link) = self.links.get_mut(&id) {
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

    /// Frees a session paired only by hearing its peer, never exchanging a byte, once no tunnel
    /// is left where this side's acceptance may still be answered: with each one closed, no
    /// late answer can establish a second session, so every tunnel this side accepted is with
    /// the session it pairs with now.
    ///
    /// The peer may still have started the session on this side's `Ready`, so the catcher keeps
    /// their key for as long as that peer would look for this side.
    fn release(&mut self) {
        if self.progress.started()
            || self
                .links
                .values()
                .any(|link| link.state != Carriage::Ready)
        {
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

    /// Each stream that isn't due has said all there is to say on each tunnel's request for it.
    #[cfg(test)]
    fn check(&self, book: &Book, due: &BTreeSet<StreamId>) {
        for (link_id, link) in &self.links {
            let caught_up = link.established() && link.caught_up;
            for id in book.ids().filter(|id| !due.contains(id)) {
                assert!(
                    !caught_up || link.streams.contains_key(&id),
                    "{id:?} has no request, and is not due"
                );
                let Some(Carried::Open(request)) = link.streams.get(&id).filter(|_| caught_up)
                else {
                    continue;
                };
                let current = self.current == Some(*link_id);
                let said = match book.stream(id) {
                    Some(Stream::Live(live)) => {
                        let sent = request.sent.max(live.unacked().0) == live.written()
                            && request.end_sent == live.ended();
                        request.said == Some(live.to_say()) && (!current || sent)
                    }
                    Some(Stream::Reset { .. }) => request.reset_sent,
                    Some(Stream::Done(_)) | None => false,
                };
                assert!(said, "{id:?} changed, and is not due");
            }
        }
    }

    /// Sends what each of `due` has to say on its request on each tunnel. A request whose body
    /// this ends is set aside.
    fn serve(&mut self, book: &mut Book, due: &BTreeSet<StreamId>) {
        for (link_id, link) in &mut self.links {
            let current = self.current == Some(*link_id);
            for id in due {
                let Some(Carried::Open(request)) = link.streams.get_mut(id) else {
                    continue;
                };
                match book.stream(*id) {
                    Some(Stream::Live(live)) => {
                        let sent = request.serve(live, current);
                        book.sent(*id, sent);
                    }
                    Some(Stream::Reset { code, .. }) => {
                        if !std::mem::replace(&mut request.reset_sent, true) {
                            request.send(Frame::Reset(*code));
                        }
                    }
                    // Serving another request for it made it done.
                    Some(Stream::Done(_)) => {}
                    None => {
                        // Answered with what ended it, then this side's body ends.
                        match book.done(*id) {
                            Some(Done::Finished { peer_total })
                                if request.said != Some((peer_total, true)) =>
                            {
                                request.send(Frame::Ack {
                                    received: peer_total,
                                    ended: true,
                                });
                            }
                            Some(Done::Reset { code, .. }) if !request.reset_sent => {
                                request.send(Frame::Reset(code));
                            }
                            _ => {}
                        }
                        link.streams.insert(*id, Carried::Ended);
                    }
                }
            }
        }
    }

    /// Sends what is due on every carrying tunnel: the stream requests and `Open`s its streams
    /// need, `Finish`, each stream's acknowledgement and unsent bytes and end on the current
    /// tunnel, the answer on a done stream's request, and the ends of the bodies once
    /// everything has arrived.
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
            // This side's halves go on there from what is acknowledged, which it has yet to hear.
            if let Some(link) = self.current.and_then(|id| self.links.get_mut(&id)) {
                link.caught_up = false;
            }
        }
        let streams = self.streams.clone();
        let mut book = streams.lock();
        let book = &mut *book;
        // What changed is all a pass visits, so what it costs follows from what happened and not
        // from how many streams are open. A tunnel that has just come to carry the session, or to
        // carry this side's halves, has yet to hear of every stream.
        let mut due = book.take_due();
        #[cfg(test)]
        self.check(book, &due);
        for link in self.links.values_mut().filter(|link| link.established()) {
            if !link.caught_up {
                link.caught_up = true;
                due.extend(book.ids());
            }
        }
        #[cfg(test)]
        {
            self.visited += due.len();
        }
        book.settle(&due);

        // Each carrying tunnel has a request for every stream that is not done, asked for in the
        // order the streams were opened. The requests may still arrive in another order.
        let (closed, heard, opened) = (book.closed(), book.peer_opened().is_some(), book.opened);
        for link in self.links.values_mut().filter(|link| link.established()) {
            for &id in due.iter().filter(|&&id| book.stream(id).is_some()) {
                if link.has_request(&id) {
                    continue;
                }
                // The catcher opens the request; the pitcher asks for it, whoever opened the
                // stream, since the peer may be done with it and so not open it.
                if !link.pitched {
                    link.open(id);
                } else if let Entry::Vacant(carried) = link.streams.entry(id) {
                    carried.insert(Carried::Asked);
                    link.send(Frame::Open(Wire::of(id, true)));
                }
            }
            if closed && link.finish_said != Some(heard) && link.out.is_some() {
                link.send(Frame::Finish { heard, opened });
                link.finish_said = Some(heard);
                self.finish_sent = true;
            }
        }

        self.serve(book, &due);
        // What this made done is answered, and its bodies ended.
        let done = book.settle(&due);
        self.serve(book, &done);

        // Every stream the peer's `Finish` counts has arrived, so none is still on its way.
        if book.closed() && book.no_more_arrive() && self.peer_heard && book.is_empty() {
            self.finished = true;
        }
        if self.finished {
            // Each established tunnel's control body ends once it has carried the final
            // `Finish`, so a tunnel that came up late, even after the session finished, is not
            // left waiting for the other side's.
            for link in self.links.values_mut() {
                if link.established() && link.out.is_some() {
                    if link.finish_said != Some(true) {
                        link.send(Frame::Finish {
                            heard: true,
                            opened,
                        });
                    }
                    link.fin();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use portal_core::{
        manifest::{Manifest, Protocol, Session},
        portal_key::GROUP_SECRET_BYTES,
    };

    use std::{
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        task::{Context, Poll, Wake, Waker},
    };

    mod random;

    use super::*;
    use crate::{Ending, PortalKey, stream::until_done};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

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
        Member::from_key(key)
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

    /// Bounds small enough for a test to reach.
    const LIMITS: Session = Session {
        stream_limit: 2,
        stream_total: 4,
        stream_window_bytes: 1 << 16,
        session_window_bytes: 1 << 20,
    };

    /// A pipe handed tunnels, numbered from 0, and what it sends on each: its control frames,
    /// and on a tunnel it caught, the stream requests it opens.
    struct Bench {
        pipe: Pipe,
        sent: Vec<mpsc::UnboundedReceiver<Frame>>,
        opened: Vec<mpsc::UnboundedReceiver<Opening>>,
    }

    impl Bench {
        /// Opens a stream of this side's.
        async fn open(&self) -> PortalStream {
            self.pipe.streams.open().await.unwrap()
        }

        /// Hands the pipe `event`, then lets it send what is due.
        fn event(&mut self, event: Event) {
            self.pipe.on_event(event);
            self.pipe.pump();
        }

        /// `peer`'s `Hello` and `Ready` on tunnel `id`, which then carries the session.
        fn carry(&mut self, peer: &SessionKey, id: u64) {
            self.event(Event::Frame(id, None, hello(peer, id)));
            self.event(Event::Frame(id, None, Frame::Ready));
            assert!(self.pipe.links[&id].established());
        }

        /// Every control frame sent on tunnel `id` since the last look.
        fn control(&mut self, id: u64) -> Vec<Frame> {
            drain(&mut self.sent[id as usize])
        }

        /// Every stream request opened on tunnel `id` since the last look.
        fn requests(&mut self, id: u64) -> Vec<Opening> {
            let mut opened = Vec::new();
            while let Ok(opening) = self.opened[id as usize].try_recv() {
                opened.push(opening);
            }
            opened
        }

        /// The catcher's request for `wire` on pitched tunnel `id`, and what it receives.
        fn request(&mut self, id: u64, wire: Wire) -> mpsc::UnboundedReceiver<Frame> {
            let (out, received) = mpsc::unbounded_channel();
            self.event(Event::Request(id, wire, out));
            received
        }

        fn frame(&mut self, id: u64, wire: Wire, frame: Frame) {
            self.event(Event::Frame(id, Some(wire), frame));
        }
    }

    fn reset_here(code: u64) -> Ending {
        Ending::Reset {
            code,
            by_peer: false,
        }
    }

    fn drain(receiver: &mut mpsc::UnboundedReceiver<Frame>) -> Vec<Frame> {
        let mut frames = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            frames.push(frame);
        }
        frames
    }

    /// A pipe handed `tunnels` tunnels it caught.
    fn pipe(tunnels: u64) -> Bench {
        pipe_of(tunnels, false)
    }

    /// A pipe handed `tunnels` tunnels, all pitched or all caught.
    fn pipe_of(tunnels: u64, pitched: bool) -> Bench {
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let streams = Streams::new(LIMITS);
        let mut pipe = Pipe::new(
            key(),
            Zeroizing::new(GROUP_KEY),
            (Adverts::default(), Keys::group()),
            Lifecycle::from_ordered([0; 5]),
            (state, streams),
        );
        let (mut sent, mut opened) = (Vec::new(), Vec::new());
        for id in 0..tunnels {
            let (out, control) = mpsc::unbounded_channel();
            let (opens, opening) = mpsc::unbounded_channel();
            let far = later(Instant::now(), Duration::from_secs(3_600));
            let opens = (!pitched).then_some(opens);
            pipe.links
                .insert(id, Link::new(pins(id), pitched, far, out, opens));
            sent.push(control);
            opened.push(opening);
        }
        Bench { pipe, sent, opened }
    }

    /// The session key `pipe` is paired with.
    fn paired(pipe: &Pipe) -> Option<[u8; 32]> {
        pipe.peer.as_ref().map(|(peer, _)| peer.session)
    }

    /// Stream `number` as a tunnel names it, by whether its catcher opened it.
    fn wire(by_catcher: bool, number: u64) -> Wire {
        Wire { by_catcher, number }
    }

    fn data(offset: u64, bytes: &'static [u8]) -> Frame {
        Frame::Data(offset, Bytes::from_static(bytes))
    }

    fn ack(received: u64, ended: bool) -> Frame {
        Frame::Ack { received, ended }
    }

    /// The failures `state` has recorded.
    fn failures(state: &Observed<PortalState>) -> Vec<crate::Event<PortalStatus>> {
        state
            .journal()
            .into_iter()
            .filter(|event| matches!(event, crate::Event::FailureOccurred(_)))
            .collect()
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
            Frame::Ready,
            Frame::Open(Wire {
                by_catcher: true,
                number: 3,
            }),
            Frame::Finish {
                heard: true,
                opened: 2,
            },
            Frame::Reset(7),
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
        let long_ready = [0, 0, 0, 2, READY, 0];
        let bad_finish = [0, 0, 0, 10, FINISH, 2, 0, 0, 0, 0, 0, 0, 0, 0];
        let short_open = [0, 0, 0, 9, OPEN, 0, 0, 0, 0, 0, 0, 0, 1];
        for body in [
            &oversized[..],
            &empty,
            &unknown,
            &bare_hello,
            &empty_data,
            &bad_ack,
            &long_ready,
            &bad_finish,
            &short_open,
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
        let mut bench = pipe(5);
        let mut state = bench.pipe.state.observe();
        let (peer, member) = (key(), key());
        // The session starts with `peer` on tunnel 0.
        bench.carry(&peer, 0);

        // The peer's `Hello` of tunnel 0, replayed on tunnel 1.
        let replayed = hello(&peer, 0);
        // The peer's key over another member's signature of tunnel 2's pins.
        let Frame::Hello(mut renamed) = hello(&member, 2) else {
            unreachable!()
        };
        renamed[..peer.public().len()].copy_from_slice(peer.public());
        // This side's own `Hello` of tunnel 3, sent back to it.
        let returned = Frame::Hello(bench.pipe.key.hello(&pins(3)));
        for (id, frame) in [(1, replayed), (2, Frame::Hello(renamed)), (3, returned)] {
            bench.event(Event::Frame(id, None, frame));
            assert!(!bench.pipe.links.contains_key(&id), "tunnel {id} is cut");
            assert!(bench.control(id).is_empty(), "nothing answers it");
        }

        // The peer's `Hello` of tunnel 4 joins it.
        bench.carry(&peer, 4);
        assert_eq!(paired(&bench.pipe), Some(*peer.public()));
        let progress = bench.pipe.progress;
        assert_eq!((progress.established, progress.refused), (2, 0));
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
        let mut bench = pipe(2);
        let (peer, member) = (key(), key());
        let shared = peer
            .rejoin_key(&bench.pipe.key.public_keys(), &GROUP_KEY)
            .unwrap();

        // Paired, with nothing passed: it publishes under the group key, and catches under it
        // and under the key its peer would start the session with.
        bench.event(Event::Frame(0, None, hello(&peer, 0)));
        assert_eq!(
            discovery(&bench.pipe),
            (None, true, vec![(shared.clone(), false)])
        );
        // A tunnel is established: the session has started, and uses its own key alone.
        bench.event(Event::Frame(0, None, Frame::Ready));
        let started = (Some(shared.clone()), false, vec![(shared, false)]);
        assert_eq!(discovery(&bench.pipe), started);
        // Another member's `Hello` changes nothing.
        bench.event(Event::Frame(1, None, hello(&member, 1)));
        assert_eq!(discovery(&bench.pipe), started);
    }

    #[test]
    fn an_end_keeps_looking_for_a_peer_that_may_have_started_without_it() {
        let mut bench = pipe(1);
        let peer = key();
        let shared = peer
            .rejoin_key(&bench.pipe.key.public_keys(), &GROUP_KEY)
            .unwrap();
        // This end accepted the peer, and the tunnel was lost before the peer's answer came.
        // The peer may hold this side's `Ready`, and so have started.
        bench.event(Event::Frame(0, None, hello(&peer, 0)));
        bench.event(Event::Down(0));
        assert_eq!(paired(&bench.pipe), None);
        // It is free to pair with anyone, and still catches under that peer's key for a while.
        assert_eq!(discovery(&bench.pipe), (None, true, vec![(shared, true)]));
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
        let mut bench = pipe(1);
        bench.pipe.advert.lock().unwrap().publication = Some(publication);
        let peer = key();

        // Joined, with no `Ready` yet: the session has not started, and its publication stands.
        bench.event(Event::Frame(0, None, hello(&peer, 0)));
        assert_eq!(published.now().status, PublicationStatus::Active);
        // The `Ready` starts the session. By the time the pipe has taken it in, with no
        // publisher running at all, nothing is published under the group key.
        bench.event(Event::Frame(0, None, Frame::Ready));
        assert_eq!(published.now().status, PublicationStatus::Retired);
        assert!(member.publications.lock().unwrap().is_empty());
        let advert = bench.pipe.advert.lock().unwrap();
        assert!(advert.publication.is_none());
        assert!(
            advert.key.is_some(),
            "the next publication takes the rejoin key"
        );
    }

    #[test]
    fn every_ready_sent_before_the_start_leaves_the_end_looking_for_that_peer() {
        // The peer is heard first on a tunnel this side pitched, where this side sends no
        // `Ready` yet, and then on one it caught, where it does.
        let mut bench = pipe(2);
        bench.pipe.links.get_mut(&0).unwrap().pitched = true;
        let peer = key();
        let shared = peer
            .rejoin_key(&bench.pipe.key.public_keys(), &GROUP_KEY)
            .unwrap();

        bench.event(Event::Frame(0, None, hello(&peer, 0)));
        assert!(bench.control(0).is_empty());
        assert_eq!(discovery(&bench.pipe), (None, true, vec![]));
        bench.event(Event::Frame(1, None, hello(&peer, 1)));
        assert_eq!(bench.control(1), [Frame::Ready]);
        assert_eq!(
            discovery(&bench.pipe),
            (None, true, vec![(shared.clone(), false)])
        );
        // Both tunnels are lost before the peer answers: it may have started on that `Ready`.
        bench.event(Event::Down(0));
        bench.event(Event::Down(1));
        assert_eq!(paired(&bench.pipe), None);
        assert_eq!(discovery(&bench.pipe), (None, true, vec![(shared, true)]));
    }

    #[tokio::test]
    async fn a_tunnel_that_does_not_come_to_carry_the_session_in_time_is_closed() {
        let mut bench = pipe(3);
        let mut state = bench.pipe.state.observe();
        let peer = key();
        let now = Instant::now();
        let (due, later_on) = (now + Duration::from_secs(1), now + Duration::from_secs(5));
        // Tunnel 0 carries the session. Tunnel 1 is joined and waits for the peer's `Ready`,
        // and tunnel 2 has heard nothing.
        bench.carry(&peer, 0);
        bench.event(Event::Frame(1, None, hello(&peer, 1)));
        let pipe = &mut bench.pipe;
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

        let mut bench = pipe(2);
        let peer = key();
        let mut settled: Vec<_> = (0..2)
            .map(|id| {
                let (decided, settled) = oneshot::channel();
                bench.pipe.links.get_mut(&id).unwrap().decided = Some(decided);
                settled
            })
            .collect();

        // Joined, with the peer's `Ready` still to come: its catcher still waits.
        bench.event(Event::Frame(0, None, hello(&peer, 0)));
        assert_eq!(settled[0].try_recv(), Err(TryRecvError::Empty));
        // Established: the catcher may knock again once the session has no tunnel.
        bench.event(Event::Frame(0, None, Frame::Ready));
        assert_eq!(settled[0].try_recv(), Err(TryRecvError::Closed));
        // Gone before it was established: the catcher knocks again.
        assert_eq!(settled[1].try_recv(), Err(TryRecvError::Empty));
        bench.event(Event::Down(1));
        assert_eq!(settled[1].try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn a_pitcher_says_ready_only_once_its_catcher_has() {
        let peer = key();
        let shared = |pipe: &Pipe| {
            peer.rejoin_key(&pipe.key.public_keys(), &GROUP_KEY)
                .unwrap()
        };

        // The catcher answers the pitcher's `Hello` at once, and from then looks for a peer that
        // may start without it.
        let mut caught = pipe_of(1, false);
        caught.event(Event::Frame(0, None, hello(&peer, 0)));
        assert_eq!(caught.control(0), [Frame::Ready]);
        let candidate = shared(&caught.pipe);
        assert_eq!(
            discovery(&caught.pipe),
            (None, true, vec![(candidate, false)])
        );

        // The pitcher says nothing to the catcher's `Hello`: no `Ready` of its own can start the
        // catcher's session before its own, so it has no one to look for yet.
        let mut pitched = pipe_of(1, true);
        pitched.event(Event::Frame(0, None, hello(&peer, 0)));
        assert!(pitched.control(0).is_empty());
        assert_eq!(discovery(&pitched.pipe), (None, true, vec![]));
        // The catcher's `Ready` starts the pitcher's session, and only then does it answer.
        pitched.event(Event::Frame(0, None, Frame::Ready));
        assert!(pitched.pipe.links[&0].established());
        assert_eq!(pitched.control(0), [Frame::Ready]);
        let started = shared(&pitched.pipe);
        assert_eq!(
            discovery(&pitched.pipe),
            (Some(started.clone()), false, vec![(started, false)])
        );
    }

    #[tokio::test]
    async fn a_message_outside_the_rules_closes_its_tunnel() {
        let peer = key();
        let joined = || Event::Frame(0, None, hello(&peer, 0));
        let ready = || Event::Frame(0, None, Frame::Ready);
        let control = |frame| Event::Frame(0, None, frame);
        let theirs = wire(false, 1);
        let on_theirs = |frame| Event::Frame(0, Some(theirs), frame);
        // What reaches one tunnel this side caught, the last message breaking a rule of
        // Step 12. On it, the peer's stream 1 is `p/1`.
        let cases = [
            // The control conversation before any `Hello`, or out of turn.
            vec![ready()],
            vec![control(Frame::Open(wire(false, 1)))],
            vec![joined(), joined()],
            vec![joined(), control(Frame::Open(wire(false, 1)))],
            vec![joined(), ready(), ready()],
            vec![
                joined(),
                control(Frame::Finish {
                    heard: false,
                    opened: 0,
                }),
            ],
            // A `Finish` that says it holds one this side never sent.
            vec![
                joined(),
                ready(),
                control(Frame::Finish {
                    heard: true,
                    opened: 0,
                }),
            ],
            // A stream's message on the control request.
            vec![joined(), ready(), control(data(0, b"x"))],
            vec![joined(), ready(), control(Frame::Reset(0))],
            // An `Open` of a number past `stream_total`, or of none.
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, LIMITS.stream_total + 1))),
            ],
            vec![joined(), ready(), control(Frame::Open(wire(false, 0)))],
            // A control message on a stream's request.
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(Frame::Ready),
            ],
            // `Data` that leaves a gap, runs past the half's end, or past the window.
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(data(1, b"x")),
            ],
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(Frame::End(0)),
                on_theirs(data(0, b"x")),
            ],
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(Frame::Data(
                    0,
                    Bytes::from(vec![0; LIMITS.stream_window_bytes as usize + 1]),
                )),
            ],
            // A half whose length changes.
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(Frame::End(1)),
                on_theirs(Frame::End(2)),
            ],
            // An `Ack` of bytes never sent, or of an end never sent.
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(ack(1, false)),
            ],
            vec![
                joined(),
                ready(),
                control(Frame::Open(wire(false, 1))),
                on_theirs(ack(0, true)),
            ],
        ];
        for (case, events) in cases.into_iter().enumerate() {
            let mut bench = pipe(1);
            let mut state = bench.pipe.state.observe();
            let shown = format!("case {case}");
            for event in events {
                bench.event(event);
            }
            assert!(bench.pipe.links.is_empty(), "the tunnel is closed: {shown}");
            assert_eq!(
                state.wait_for_failure().await.ok(),
                Some(Failure::InvalidMessage),
                "{shown}"
            );
        }

        // A body that leaves the schema fails. One that ends changes nothing: the peer ends a
        // body only once nothing more is due on it.
        for (event, fails) in [(Event::Malformed(0), true), (Event::BodyEnded, false)] {
            let mut bench = pipe(1);
            let state = bench.pipe.state.observe();
            bench.carry(&peer, 0);
            bench.event(event);
            assert_eq!(bench.pipe.links.is_empty(), fails);
            let expected = fails.then_some(crate::Event::FailureOccurred(Failure::InvalidMessage));
            assert_eq!(failures(&state), Vec::from_iter(expected));
        }
    }

    #[tokio::test]
    async fn a_pitched_tunnel_takes_requests_only_for_streams_that_may_be_open() {
        let peer = key();
        // On a tunnel this side pitched, the catcher's streams are `c/n` and this side's `p/n`.
        let cases: [(&str, Vec<Wire>); 4] = [
            (
                "one of this side's that it never opened",
                vec![wire(false, 1)],
            ),
            ("the same stream twice", vec![wire(true, 1), wire(true, 1)]),
            (
                "more than stream_limit at once",
                vec![wire(true, 1), wire(true, 2), wire(true, 3)],
            ),
            (
                "a number past stream_total",
                vec![wire(true, LIMITS.stream_total + 1)],
            ),
        ];
        for (what, wires) in cases {
            let mut bench = pipe_of(1, true);
            let mut state = bench.pipe.state.observe();
            bench.carry(&peer, 0);
            let _requests: Vec<_> = wires
                .into_iter()
                .map(|wire| bench.request(0, wire))
                .collect();
            assert!(bench.pipe.links.is_empty(), "the tunnel is closed: {what}");
            assert_eq!(
                state.wait_for_failure().await.ok(),
                Some(Failure::InvalidMessage),
                "{what}"
            );
        }

        // A request before the tunnel carries the session is refused too.
        let mut bench = pipe_of(1, true);
        bench.event(Event::Frame(0, None, hello(&peer, 0)));
        let _request = bench.request(0, wire(true, 1));
        assert!(bench.pipe.links.is_empty());
    }

    #[test]
    fn a_tunnel_names_a_stream_by_who_opened_it_from_its_own_roles() {
        let local = StreamId {
            opener: Opener::Local,
            number: 3,
        };
        let peer = StreamId {
            opener: Opener::Peer,
            number: 3,
        };
        // On a tunnel this side caught, its own stream is the catcher's; on one it pitched, the
        // pitcher's. The peer's is the other.
        assert_eq!(Wire::of(local, false).path(), "/c/3");
        assert_eq!(Wire::of(local, true).path(), "/p/3");
        assert_eq!(Wire::of(peer, false).path(), "/p/3");
        assert_eq!(Wire::of(peer, true).path(), "/c/3");
        // Each side reads the other's name back as the same stream.
        for pitched in [false, true] {
            for id in [local, peer] {
                let named = Wire::parse(&Wire::of(id, pitched).path()).unwrap();
                assert_eq!(named.id(pitched), id);
                let mirrored = StreamId {
                    opener: match id.opener {
                        Opener::Local => Opener::Peer,
                        Opener::Peer => Opener::Local,
                    },
                    ..id
                };
                assert_eq!(named.id(!pitched), mirrored);
            }
        }
        for path in [
            "/",
            "/c/0",
            "/c/01",
            "/x/1",
            "/c/1/",
            "/c/",
            "/c/+1",
            "/c/18446744073709551616",
        ] {
            assert_eq!(Wire::parse(path), None, "{path}");
        }
    }

    /// Takes every frame on each of `requests`, keyed by the stream's wire name.
    fn take(requests: &mut [Opening]) -> HashMap<Wire, Vec<Frame>> {
        requests
            .iter_mut()
            .map(|(wire, frames)| (*wire, drain(frames)))
            .collect()
    }

    #[tokio::test]
    async fn each_stream_travels_on_its_own_request_and_a_stalled_one_holds_back_no_other() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        bench.control(0);
        let (mut first, mut second) = (bench.open().await, bench.open().await);
        first.write_all(b"one").await.unwrap();
        second.write_all(b"two").await.unwrap();
        bench.pipe.pump();

        // The catcher opens a request for each of its streams, and each carries its own bytes,
        // after its first `Ack`.
        let mut requests = bench.requests(0);
        let (one, two) = (wire(true, 1), wire(true, 2));
        let sent = take(&mut requests);
        assert_eq!(sent[&one], [ack(0, false), data(0, b"one")]);
        assert_eq!(sent[&two], [ack(0, false), data(0, b"two")]);

        // The peer fills the first stream's window, which its application never reads, and
        // writes to the second, whose application reads at once.
        let full = Bytes::from(vec![7; LIMITS.stream_window_bytes as usize]);
        for offset in (0..full.len()).step_by(DATA_LIMIT_BYTES) {
            let chunk = full.slice(offset..offset + DATA_LIMIT_BYTES);
            bench.frame(0, one, Frame::Data(offset as u64, chunk));
        }
        bench.frame(0, two, data(0, b"hello"));
        let mut read = [0; 5];
        second.read_exact(&mut read).await.unwrap();
        assert_eq!(&read, b"hello");
        bench.pipe.pump();

        // The second is acknowledged; the first, never read, holds its window and no more.
        let sent = take(&mut requests);
        assert_eq!(sent[&two], [ack(5, false)]);
        assert!(sent[&one].is_empty());
        bench.frame(0, one, data(LIMITS.stream_window_bytes, b"x"));
        assert!(
            bench.pipe.links.is_empty(),
            "past the window breaks the rules"
        );
    }

    /// A layer that bounds what a side holds unacknowledged counts on this: an answer shows that
    /// what it answers is acknowledged.
    #[tokio::test]
    async fn what_was_read_is_acknowledged_before_what_is_written_after() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let mut stream = bench.open().await;
        bench.pipe.pump();
        let mut requests = bench.requests(0);
        let ours = wire(true, 1);
        assert_eq!(take(&mut requests)[&ours], [ack(0, false)]);

        bench.frame(0, ours, data(0, b"question"));
        let mut read = [0; 8];
        stream.read_exact(&mut read).await.unwrap();
        stream.write_all(b"answer").await.unwrap();
        bench.pipe.pump();
        assert_eq!(
            take(&mut requests)[&ours],
            [ack(8, false), data(0, b"answer")]
        );
    }

    /// So what a session costs follows from what happens in it, and not from what is open.
    #[tokio::test]
    async fn a_pass_visits_only_the_streams_that_changed() {
        let mut bench = pipe(2);
        let peer = key();
        bench.carry(&peer, 0);
        bench.pipe.streams.lock().limits = Session {
            stream_limit: 50,
            stream_total: 50,
            ..LIMITS
        };
        let mut busy = bench.open().await;
        let mut idle = Vec::new();
        for _ in 0..20 {
            idle.push(bench.open().await);
        }
        let visits = |bench: &mut Bench| {
            bench.pipe.pump();
            std::mem::take(&mut bench.pipe.visited)
        };
        assert_eq!(visits(&mut bench), 21);
        assert_eq!(visits(&mut bench), 0);
        busy.write_all(b"news").await.unwrap();
        assert_eq!(visits(&mut bench), 1);

        // Another tunnel hears of each, once.
        bench.requests(0);
        bench.carry(&peer, 1);
        assert_eq!(visits(&mut bench), 21);
        assert_eq!(bench.requests(1).len(), 21);
        assert_eq!(visits(&mut bench), 0);
    }

    /// A waker as a runtime makes one: its clones wake the same task. It counts how often.
    #[derive(Default)]
    struct Task(AtomicUsize);
    impl Wake for Task {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whatever ends a wait for a stream wakes who waits.
    #[test]
    fn who_waits_for_a_stream_is_woken_by_all_that_ends_the_wait() {
        type Cause = fn(&mut Book, StreamId);
        let always: [Cause; 3] = [
            |book, id| assert!(book.reset(id, 7)),
            |book, id| book.peer_reset(id, 7),
            |book, _| book.end(End::Broken),
        ];
        let reads: [Cause; 2] = [
            |book, id| {
                let news = Bytes::from_static(b"news");
                book.change(id, |live| live.data(0, &news, 4).unwrap());
            },
            |book, id| book.change(id, |live| live.end(0).unwrap()).unwrap(),
        ];
        let writes: [Cause; 2] = [
            |book, id| book.change(id, |live| live.ack(1, false).unwrap()).unwrap(),
            |book, id| book.change(id, Live::finish).unwrap(),
        ];
        // What waits: a reader, a writer for the stream's window, a writer for the session's.
        for (reader, stream_window, session_window, causes) in [
            (true, 4, 8, reads),
            (false, 4, 8, writes),
            (false, 8, 4, writes),
        ] {
            for cause in causes.into_iter().chain(always) {
                let streams = Streams::new(Session {
                    stream_window_bytes: stream_window,
                    session_window_bytes: session_window,
                    ..LIMITS
                });
                let woken = Arc::new(Task::default());
                let waker = Waker::from(woken.clone());
                let mut context = Context::from_waker(&waker);
                let mut opening = std::pin::pin!(streams.open());
                let Poll::Ready(Ok(mut stream)) = opening.as_mut().poll(&mut context) else {
                    panic!("there is room");
                };
                let id = stream.id();
                let mut stream = std::pin::Pin::new(&mut stream);
                if reader {
                    let mut room = [0; 4];
                    let mut out = tokio::io::ReadBuf::new(&mut room);
                    assert!(stream.poll_read(&mut context, &mut out).is_pending());
                } else {
                    let first = stream.as_mut().poll_write(&mut context, b"news");
                    assert!(matches!(first, Poll::Ready(Ok(4))));
                    assert!(stream.poll_write(&mut context, b"more").is_pending());
                }
                assert_eq!(woken.0.load(Ordering::Relaxed), 0);
                cause(&mut streams.lock(), id);
                assert_eq!(woken.0.load(Ordering::Relaxed), 1);
            }
        }
    }

    /// The end of the session, from either side, ends each wait to open a stream or to take one.
    #[test]
    fn who_waits_for_a_stream_to_begin_is_woken_as_the_session_ends() {
        let causes: [fn(&mut Book); 2] = [|book| book.end(End::Broken), Book::close];
        for cause in causes {
            let streams = Streams::new(Session {
                stream_limit: 0,
                ..LIMITS
            });
            let woken = Arc::new(Task::default());
            let waker = Waker::from(woken.clone());
            let mut context = Context::from_waker(&waker);
            let mut opening = std::pin::pin!(streams.open());
            let mut accepting = std::pin::pin!(streams.accept());
            assert!(opening.as_mut().poll(&mut context).is_pending());
            assert!(accepting.as_mut().poll(&mut context).is_pending());
            cause(&mut streams.lock());
            assert_eq!(woken.0.load(Ordering::Relaxed), 2);
        }
    }

    /// Those that wait for the session's window are woken in the order that they came, and one that
    /// has written waits behind the others.
    #[test]
    fn writers_wait_for_the_sessions_window_in_turn() {
        struct Named(usize, Arc<Mutex<Vec<usize>>>);
        impl Wake for Named {
            fn wake(self: Arc<Self>) {
                self.1.lock().unwrap().push(self.0);
            }
        }
        let streams = Streams::new(Session {
            stream_limit: 3,
            stream_window_bytes: 8,
            session_window_bytes: 1,
            ..LIMITS
        });
        let woken = Arc::new(Mutex::new(Vec::new()));
        let ids = [0; 3].map(|_| streams.lock().open());
        let wait = |which: usize| {
            let waker = Waker::from(Arc::new(Named(which, woken.clone())));
            streams.lock().wait_to_write(ids[which], true, &waker);
        };
        let write = |which: usize| {
            let mut book = streams.lock();
            book.change(ids[which], |live| live.write(b"n")).unwrap();
        };
        let acknowledge = |which: usize| {
            let mut book = streams.lock();
            let written = book.live(ids[which]).unwrap().written();
            let ack = book.change(ids[which], |live| live.ack(written, false));
            ack.unwrap().unwrap();
            std::mem::take(&mut *woken.lock().unwrap())
        };
        write(1);
        [2, 0, 1].into_iter().for_each(wait);
        assert_eq!(acknowledge(1), [2, 0, 1]);
        write(2);
        // Whichever asks first, they keep their places.
        [2, 1, 0].into_iter().for_each(wait);
        assert_eq!(acknowledge(2), [0, 1, 2]);
    }

    /// The peer was done as it sent its last acknowledgement, so it answers the reset with nothing
    /// else.
    #[tokio::test]
    async fn a_reset_that_crosses_the_last_acknowledgement_is_done_with_it() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let mut stream = bench.open().await;
        stream.shutdown().await.unwrap();
        bench.pipe.pump();
        let ours = wire(true, 1);
        bench.frame(0, ours, Frame::End(0));
        let mut requests = bench.requests(0);
        let said = drain(&mut requests[0].1);
        assert_eq!(said, [ack(0, false), Frame::End(0), ack(0, true)]);
        stream.reset(9);
        bench.pipe.pump();
        bench.frame(0, ours, ack(0, true));
        let by_peer = false;
        assert_eq!(stream.ending(), Some(Ending::Reset { code: 9, by_peer }));
    }

    #[tokio::test]
    async fn a_stream_that_is_dropped_is_ended() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let stream = bench.open().await;
        bench.pipe.pump();
        let mut requests = bench.requests(0);
        take(&mut requests);
        drop(stream);
        bench.pipe.pump();
        assert_eq!(take(&mut requests)[&wire(true, 1)], [Frame::End(0)]);
    }

    /// Nobody will take them, and one left open would keep the session from ending.
    #[tokio::test]
    async fn closing_resets_the_streams_that_were_not_taken() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let theirs = wire(false, 1);
        bench.event(Event::Frame(0, None, Frame::Open(theirs)));
        let mut requests = bench.requests(0);
        take(&mut requests);
        bench.pipe.streams.close();
        bench.pipe.pump();
        assert_eq!(take(&mut requests)[&theirs], [Frame::Reset(0)]);
    }

    #[tokio::test]
    async fn who_waits_for_a_stream_is_told_that_the_peer_opens_no_more() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let streams = bench.pipe.streams.clone();
        let accepting = tokio::spawn(async move { streams.accept().await.is_none() });
        tokio::task::yield_now().await;
        let (heard, opened) = (false, 0);
        bench.event(Event::Frame(0, None, Frame::Finish { heard, opened }));
        assert!(within("no more come", accepting).await.unwrap());
    }

    #[tokio::test]
    async fn a_finish_that_counts_fewer_streams_than_arrived_is_refused() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        // In another order than they were opened in.
        for number in [2, 1] {
            bench.event(Event::Frame(0, None, Frame::Open(wire(false, number))));
        }
        let (heard, opened) = (false, 1);
        bench.event(Event::Frame(0, None, Frame::Finish { heard, opened }));
        assert_eq!(bench.pipe.streams.lock().peer_opened(), None);
    }

    /// Where more is left to read, too, so that the peer doesn't wait on a reader that pauses.
    #[tokio::test]
    async fn a_quarter_of_the_window_read_is_acknowledged() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let mut stream = bench.open().await;
        bench.pipe.pump();
        let quarter = LIMITS.stream_window_bytes as usize / 4;
        let bytes: &'static [u8] = Box::leak(vec![0; 2 * quarter].into_boxed_slice());
        bench.frame(0, wire(true, 1), data(0, bytes));
        // What opening it told.
        bench.pipe.streams.notify.notified().await;
        stream.read_exact(&mut vec![0; quarter]).await.unwrap();
        let told = bench.pipe.streams.notify.notified();
        within("the pipe is told", told).await;
    }

    #[test]
    fn nothing_is_written_after_the_end() {
        let mut book = Book::new(LIMITS);
        let id = book.open();
        book.change(id, Live::finish);
        assert_eq!(book.change(id, |live| live.write(b"late")), Some(false));
        assert_eq!(book.live(id).unwrap().written(), 0);
    }

    #[tokio::test]
    async fn a_write_after_the_end_fails() {
        let bench = pipe(1);
        let mut stream = bench.open().await;
        stream.shutdown().await.unwrap();
        let error = stream.write_all(b"late").await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    /// One that waits for a stream to be done is woken by the pass that finds it so.
    #[tokio::test]
    async fn who_waits_for_a_stream_to_be_done_is_woken() {
        let mut bench = pipe(2);
        let stream = bench.open().await;
        let waits = tokio::spawn(stream.done());
        tokio::task::yield_now().await;
        bench.pipe.streams.lock().peer_reset(stream.id(), 7);
        bench.pipe.pump();
        let ending = within("the stream is done", waits).await.unwrap();
        assert_eq!(
            ending,
            Ending::Reset {
                code: 7,
                by_peer: true
            }
        );
    }

    /// The side that didn't open a stream counts it until it has both ended its half and
    /// acknowledged the other's end.
    #[test]
    fn a_stream_of_the_peers_counts_until_this_side_sent_all_it_had_to() {
        let acknowledged = Some((0, true));
        let end = Sent {
            end: true,
            ..Sent::default()
        };
        let ack = Sent {
            acknowledged,
            end: false,
        };
        for order in [[end, ack], [ack, end]] {
            let mut book = Book::new(LIMITS);
            let id = StreamId {
                opener: Opener::Peer,
                number: 1,
            };
            assert!(book.named(id));
            book.change(id, |live| live.end(0).unwrap());
            for sent in order {
                assert_eq!(book.counted(Opener::Peer), 1);
                book.sent(id, sent);
            }
            assert_eq!(book.counted(Opener::Peer), 0);
        }
    }

    #[test]
    fn the_acknowledgement_that_finishes_a_stream_counts_its_bytes() {
        let mut book = Book::new(LIMITS);
        let id = book.open();
        book.change(id, |live| {
            assert!(live.write(b"news"));
            live.finish();
            live.end(0).unwrap();
        });
        let acknowledged = Some((0, true));
        let end = true;
        book.sent(id, Sent { acknowledged, end });
        book.change(id, |live| live.ack(4, true).unwrap());
        assert!(matches!(book.stream(id), Some(Stream::Done(_))));
        assert_eq!((book.written, book.acked), (4, 4));
    }

    #[tokio::test]
    async fn what_was_sent_on_a_lost_tunnel_is_sent_again_on_one_that_carries_already() {
        let mut bench = pipe(2);
        let peer = key();
        bench.carry(&peer, 0);
        bench.carry(&peer, 1);
        let mut stream = bench.open().await;
        bench.pipe.pump();
        let (first, other) = match bench.pipe.current {
            Some(0) => (0, 1),
            _ => (1, 0),
        };
        let ours = wire(true, 1);
        let mut requests = [bench.requests(first), bench.requests(other)];
        stream.write_all(b"news").await.unwrap();
        bench.pipe.pump();
        let sent = [ack(0, false), data(0, b"news")];
        assert_eq!(take(&mut requests[0])[&ours], sent);
        assert_eq!(take(&mut requests[1])[&ours], sent[..1]);
        bench.event(Event::Down(first));
        bench.pipe.pump();
        assert_eq!(take(&mut requests[1])[&ours], sent[1..]);
    }

    #[tokio::test]
    async fn the_end_of_a_half_is_sent_though_nothing_else_happens() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let mut stream = bench.open().await;
        bench.pipe.pump();
        let mut requests = bench.requests(0);
        take(&mut requests);
        stream.shutdown().await.unwrap();
        bench.pipe.pump();
        assert_eq!(take(&mut requests)[&wire(true, 1)], [Frame::End(0)]);
    }

    #[tokio::test]
    async fn a_request_asked_for_after_its_stream_is_done_is_answered() {
        let mut bench = pipe(2);
        let peer = key();
        bench.carry(&peer, 0);
        let stream = bench.open().await;
        bench.pipe.pump();
        stream.reset(7);
        // It isn't held from then, though it is not done.
        bench.pipe.pump();
        assert!(!bench.pipe.streams.lock().held());
        bench.frame(0, wire(true, 1), Frame::Reset(7));
        assert_eq!(stream.done().await, reset_here(7));
        bench.carry(&peer, 1);
        assert!(bench.requests(1).is_empty());
        bench.event(Event::Frame(1, None, Frame::Open(wire(true, 1))));
        let mut requests = bench.requests(1);
        assert_eq!(take(&mut requests)[&wire(true, 1)], [Frame::Reset(7)]);
    }

    #[tokio::test]
    async fn a_reset_makes_room_in_the_sessions_window() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        bench.pipe.streams.lock().limits.session_window_bytes = 4;
        let (mut full, mut waits) = (bench.open().await, bench.open().await);
        full.write_all(b"full").await.unwrap();
        let writing = tokio::spawn(async move { waits.write_all(b"more").await });
        tokio::task::yield_now().await;
        assert!(!writing.is_finished());
        full.reset(0);
        within("room", writing).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_stream_finishes_once_each_side_holds_the_others_end() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        let mut stream = bench.open().await;
        stream.write_all(b"hi").await.unwrap();
        stream.shutdown().await.unwrap();
        bench.pipe.pump();
        let mut requests = bench.requests(0);
        let ours = wire(true, 1);
        assert_eq!(
            take(&mut requests)[&ours],
            [ack(0, false), data(0, b"hi"), Frame::End(2)]
        );

        // The peer acknowledges every byte and the end, and ends its own half empty.
        bench.frame(0, ours, ack(2, true));
        bench.frame(0, ours, Frame::End(0));
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
        bench.pipe.pump();
        // Done: this side acknowledged the peer's end, and its body on the request ended.
        {
            let book = bench.pipe.streams.lock();
            assert!(book.is_empty());
            assert_eq!(
                book.done(stream.id()),
                Some(Done::Finished { peer_total: 0 })
            );
        }
        // Its handle sees it too.
        assert_eq!(stream.ending(), Some(Ending::Finished));
        assert_eq!(stream.done().await, Ending::Finished);
        let (_, frames) = &mut requests[0];
        assert_eq!(drain(frames), [ack(0, true)]);
        assert!(frames.is_closed());
        let link = &bench.pipe.links[&0];
        let carried = link.streams.get(&stream.id());
        assert!(matches!(carried, Some(Carried::Ended)));
    }

    #[tokio::test]
    async fn the_peers_streams_arrive_by_open_or_request_and_count_against_its_limit() {
        let peer = key();
        // On a tunnel this side catches, the pitcher's `Open` makes this side open the request.
        let mut caught = pipe(1);
        caught.carry(&peer, 0);
        caught.event(Event::Frame(0, None, Frame::Open(wire(false, 1))));
        let requests = caught.requests(0);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, wire(false, 1));
        let taken = caught.pipe.streams.accept().await.unwrap();
        assert_eq!(
            taken.id(),
            StreamId {
                opener: Opener::Peer,
                number: 1
            }
        );

        // On one it pitches, the catcher's request brings the stream; a stream the peer resets
        // no longer counts, so another may arrive in its place.
        let mut pitched = pipe_of(1, true);
        pitched.carry(&peer, 0);
        let mut first = pitched.request(0, wire(true, 1));
        let _second = pitched.request(0, wire(true, 2));
        pitched.frame(0, wire(true, 1), Frame::Reset(9));
        assert_eq!(drain(&mut first), [ack(0, false), Frame::Reset(9)]);
        let _third = pitched.request(0, wire(true, 3));
        assert!(pitched.pipe.links.contains_key(&0));
        let book = pitched.pipe.streams.lock();
        assert_eq!(book.arrived, 3);
        assert_eq!(
            book.done(StreamId {
                opener: Opener::Peer,
                number: 1
            }),
            Some(Done::Reset {
                code: 9,
                by_peer: true
            })
        );
    }

    #[test]
    fn waiting_on_a_streams_ending_again_and_again_keeps_one_waker() {
        let streams = Streams::new(LIMITS);
        let id = streams.lock().open();
        let mut waiting = std::pin::pin!(until_done(streams.clone(), id));
        let task = Arc::new(Task::default());
        let waker = Waker::from(task.clone());
        let mut context = Context::from_waker(&waker);
        // Polled as a future in a `select!` is, once per wake-up.
        for _ in 0..100 {
            assert!(waiting.as_mut().poll(&mut context).is_pending());
        }
        assert_eq!(streams.lock().waiting(), 1);
        // The one place still wakes it when the session ends.
        streams.lock().end(End::Abandoned);
        assert_eq!(task.0.load(Ordering::Relaxed), 1);
        assert_eq!(
            waiting.as_mut().poll(&mut context),
            Poll::Ready(Ending::Unfinished(End::Abandoned))
        );
    }

    /// As in a `select!` in a loop, where the others go on being ready.
    #[tokio::test]
    async fn what_waited_and_was_dropped_is_forgotten() {
        let mut bench = pipe(1);
        bench.carry(&key(), 0);
        let streams = bench.pipe.streams.clone();
        let (mut one, mut other) = (bench.open().await, bench.open().await);
        streams.lock().limits.session_window_bytes = 3;
        one.write_all(b"now").await.unwrap();
        let mut context = Context::from_waker(std::task::Waker::noop());
        for _ in 0..100 {
            let mut opening = std::pin::pin!(streams.open());
            let mut accepting = std::pin::pin!(streams.accept());
            let mut done = std::pin::pin!(one.done());
            let mut writing = std::pin::pin!(other.write_all(b"later"));
            assert!(opening.as_mut().poll(&mut context).is_pending());
            assert!(accepting.as_mut().poll(&mut context).is_pending());
            assert!(done.as_mut().poll(&mut context).is_pending());
            assert!(writing.as_mut().poll(&mut context).is_pending());
            assert_eq!(streams.lock().waiting(), 4);
            bench.pipe.pump();
        }
        // A stream has one writer, whose place stays with it.
        assert_eq!(streams.lock().waiting(), 1);
    }

    #[tokio::test]
    async fn opening_waits_while_this_side_holds_stream_limit_of_its_own() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        let (first, _second) = (bench.open().await, bench.open().await);
        let streams = bench.pipe.streams.clone();
        let third = tokio::spawn(async move { streams.open().await.map(|stream| stream.id()) });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!third.is_finished(), "a third waits for room");

        // The first is reset, and the peer answers: it no longer counts.
        let ended = first.done();
        first.reset(5);
        assert_eq!(first.ending(), None, "the peer has not answered yet");
        bench.pipe.pump();
        let id = first.id();
        let ours = Wire::of(id, false);
        bench.frame(0, ours, Frame::Reset(5));
        let opened = within("the third stream opened", third).await.unwrap();
        assert_eq!(opened.unwrap().number, 3);
        assert_eq!(
            within("the first stream's ending", ended).await,
            Ending::Reset {
                code: 5,
                by_peer: false
            }
        );
        assert_eq!(
            first.reset_by_peer(),
            None,
            "this side reset it, and the peer answered"
        );
    }

    #[tokio::test]
    async fn a_reset_lowers_the_published_bytes_held_unacknowledged() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        let (mut first, mut second) = (bench.open().await, bench.open().await);
        first.write_all(b"hello").await.unwrap();
        second.write_all(b"abc").await.unwrap();
        bench.pipe.pump();
        let (one, two) = (wire(true, 1), wire(true, 2));
        let published = |bench: &mut Bench| {
            bench.pipe.publish();
            let progress = bench.pipe.state.now().progress;
            (progress.written, progress.acked, progress.unacked)
        };
        assert_eq!(published(&mut bench), (8, 0, 8));

        // The peer acknowledges part of the first stream: those bytes are no longer held.
        bench.frame(0, one, ack(2, false));
        assert_eq!(published(&mut bench), (8, 2, 6));

        // This side resets the first stream: its 3 unacknowledged bytes are dropped. `acked`
        // stays where it was, so `written - acked` still counts them.
        first.reset(3);
        assert_eq!(published(&mut bench), (8, 2, 3));

        // The peer resets the second: its 3 are dropped too, and nothing is held.
        bench.frame(0, two, Frame::Reset(7));
        assert_eq!(published(&mut bench), (8, 2, 0));
    }

    #[tokio::test]
    async fn open_and_reset_are_said_again_on_the_next_tunnel() {
        let mut bench = pipe_of(2, true);
        let peer = key();
        bench.carry(&peer, 0);
        bench.control(0);
        let (announced, reset) = (bench.open().await, bench.open().await);
        bench.pipe.pump();
        assert_eq!(
            bench.control(0),
            [Frame::Open(wire(false, 1)), Frame::Open(wire(false, 2))]
        );
        // The catcher opens the second's request, and this side resets it there; then the
        // tunnel is lost before either answer comes.
        let mut first = bench.request(0, wire(false, 2));
        reset.reset(4);
        bench.pipe.pump();
        assert_eq!(drain(&mut first), [ack(0, false), Frame::Reset(4)]);
        bench.event(Event::Down(0));

        // On the next tunnel, `Open` again for both, and the `Reset` on its new request.
        bench.carry(&peer, 1);
        let control = bench.control(1);
        assert!(
            control.contains(&Frame::Open(wire(false, 1)))
                && control.contains(&Frame::Open(wire(false, 2)))
        );
        let mut again = bench.request(1, wire(false, 2));
        assert_eq!(drain(&mut again), [Frame::Reset(4)]);
        let mut carried = bench.request(1, wire(false, 1));
        assert_eq!(drain(&mut carried), [ack(0, false)]);
        drop(announced);
    }

    #[tokio::test]
    async fn a_session_finishes_once_each_side_heard_the_others_finish() {
        let mut bench = pipe(2);
        let peer = key();
        bench.carry(&peer, 0);
        bench.control(0);
        // Closed with nothing open: it says so, and waits to hear the peer's.
        bench.pipe.streams.close();
        bench.pipe.pump();
        assert_eq!(
            bench.control(0),
            [Frame::Finish {
                heard: false,
                opened: 0
            }]
        );
        assert!(!bench.pipe.finished);
        // The peer's `Finish`, before it has heard this side's: this side says it heard.
        bench.event(Event::Frame(
            0,
            None,
            Frame::Finish {
                heard: false,
                opened: 0,
            },
        ));
        assert_eq!(
            bench.control(0),
            [Frame::Finish {
                heard: true,
                opened: 0
            }]
        );
        assert!(!bench.pipe.finished);
        // Now each has heard the other's: finished, and the control body ends.
        bench.event(Event::Frame(
            0,
            None,
            Frame::Finish {
                heard: true,
                opened: 0,
            },
        ));
        assert!(bench.pipe.finished);
        assert!(bench.control(0).is_empty());
        assert!(bench.pipe.links[&0].out.is_none());
        // A tunnel that comes to carry the session after it finished is told so, and its
        // control body ends too, so it never holds the session open.
        bench.carry(&peer, 1);
        assert_eq!(
            bench.control(1),
            [
                Frame::Ready,
                Frame::Finish {
                    heard: true,
                    opened: 0
                }
            ]
        );
        assert!(bench.pipe.links[&1].out.is_none());
    }

    #[tokio::test]
    async fn a_pitcher_asks_for_the_peers_stream_too_since_the_peer_may_be_done_with_it() {
        let mut bench = pipe_of(2, true);
        let peer = key();
        bench.carry(&peer, 0);
        // The catcher's stream 1 arrives by its request, and the tunnel is then lost.
        let _request = bench.request(0, wire(true, 1));
        bench.event(Event::Down(0));

        // On the next tunnel the stream is not done for this side, which asks for its request:
        // the peer may be done with it, and would not open one.
        bench.carry(&peer, 1);
        assert_eq!(bench.control(1), [Frame::Ready, Frame::Open(wire(true, 1))]);
    }

    #[tokio::test]
    async fn accepting_ends_once_the_peers_finish_counts_every_stream_it_opened() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        bench.event(Event::Frame(0, None, Frame::Open(wire(false, 1))));
        let first = bench.pipe.streams.accept().await.unwrap();
        assert_eq!(first.number(), 1);
        // The peer opens no more, having opened two: the second is still on its way.
        bench.event(Event::Frame(
            0,
            None,
            Frame::Finish {
                heard: false,
                opened: 2,
            },
        ));
        let streams = bench.pipe.streams.clone();
        let accepting = tokio::spawn(async move {
            let second = streams.accept().await.map(|stream| stream.number());
            (second, streams.accept().await.is_none())
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!accepting.is_finished(), "the second stream may still come");
        bench.event(Event::Frame(0, None, Frame::Open(wire(false, 2))));
        let accepted = within("the second stream, then no more", accepting).await;
        assert_eq!(accepted.unwrap(), (Some(2), true));

        // A stream past what the peer said it opened breaks the rules.
        let mut state = bench.pipe.state.observe();
        bench.event(Event::Frame(0, None, Frame::Open(wire(false, 3))));
        assert!(bench.pipe.links.is_empty());
        assert_eq!(
            state.wait_for_failure().await.ok(),
            Some(Failure::InvalidMessage)
        );
    }

    #[test]
    fn a_finish_that_counts_fewer_streams_than_arrived_breaks_the_rules() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        bench.event(Event::Frame(0, None, Frame::Open(wire(false, 2))));
        bench.event(Event::Frame(
            0,
            None,
            Frame::Finish {
                heard: false,
                opened: 1,
            },
        ));
        assert!(bench.pipe.links.is_empty());
    }

    #[tokio::test]
    async fn a_session_finishes_only_once_every_stream_the_peer_opened_arrived() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        bench.pipe.streams.close();
        bench.pipe.pump();
        // The peer heard this side's `Finish` and opened one stream, which has not arrived.
        bench.event(Event::Frame(
            0,
            None,
            Frame::Finish {
                heard: true,
                opened: 1,
            },
        ));
        assert!(!bench.pipe.finished);
        // It arrives, and since this side closed, it is reset at once; the peer answers.
        bench.event(Event::Frame(0, None, Frame::Open(wire(false, 1))));
        let theirs = wire(false, 1);
        bench.frame(0, theirs, Frame::Reset(0));
        assert!(bench.pipe.finished);
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_session_keeps_a_stream_its_application_holds_however_idle() {
        let member = member();
        // It finds no one, so nothing ends the session but its own patience.
        let portal = member.open_finding(Surface::none(), false).unwrap();
        let mut state = portal.state();
        let mut stream = portal.open_stream().await.unwrap();
        stream.write_all(b"x").await.unwrap();
        let lifecycle = member.key.manifest().settings().lifecycle;
        let patience = Duration::from_secs(lifecycle.rejoin_budget_seconds);

        // The application lets the session go and keeps the stream, idle for many patiences.
        drop(portal);
        tokio::time::sleep(3 * patience).await;
        assert_eq!(state.now().ended(), None, "{:?}", state.now());
        // Once it lets the stream go too, the session waits its patience, then gives up on
        // the byte no one took.
        drop(stream);
        // Paused time runs straight to the next deadline, so no bound is needed here.
        let ended = state.settled().await;
        assert_eq!(ended.ended(), Some(End::Abandoned), "{ended:?}");
    }

    #[tokio::test]
    async fn a_stream_counts_against_its_openers_limit_until_it_is_done() {
        let mut bench = pipe(1);
        let peer = key();
        bench.carry(&peer, 0);
        let (mut first, _second) = (bench.open().await, bench.open().await);
        first.shutdown().await.unwrap();
        bench.pipe.pump();
        let ours = Wire::of(first.id(), false);
        // The peer takes every byte and the end, and ends its own half: the first is not done
        // until its application reads that end, so it still counts.
        bench.frame(0, ours, ack(0, true));
        bench.frame(0, ours, data(0, b"x"));
        bench.frame(0, ours, Frame::End(1));
        let streams = bench.pipe.streams.clone();
        let third = tokio::spawn(async move { streams.open().await.map(|stream| stream.id()) });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!third.is_finished(), "the first still holds its request");
        let mut rest = Vec::new();
        first.read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest, b"x");
        bench.pipe.pump();
        let opened = within("the third stream opened", third).await.unwrap();
        assert_eq!(opened.unwrap().number, 3);
    }

    #[test]
    fn a_late_acceptance_never_establishes_a_second_session() {
        let mut bench = pipe(3);
        let (x, y) = (key(), key());
        // X is heard on tunnels 0 and 1 and closes tunnel 0 on this side before anything was
        // exchanged; Y, heard on 2, is another session, so its tunnel is closed, and its
        // acceptance, already on its way, lands nowhere; X's answer on 1 comes last.
        for event in [
            Event::Frame(0, None, hello(&x, 0)),
            Event::Frame(1, None, hello(&x, 1)),
            Event::Down(0),
            Event::Frame(2, None, hello(&y, 2)),
            Event::Frame(2, None, Frame::Ready),
            Event::Frame(1, None, Frame::Ready),
        ] {
            bench.event(event);
        }
        let pipe = &bench.pipe;
        assert!(
            !pipe.links.contains_key(&2),
            "another session's tunnel is closed"
        );
        assert_eq!(pipe.progress.refused, 1);
        // One tunnel carries the session: the second with X.
        let carrying: Vec<_> = pipe
            .links
            .iter()
            .filter(|(_, link)| link.established())
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(carrying, [1]);
        assert_eq!(paired(pipe), Some(*x.public()));
    }

    #[test]
    fn a_pairing_whose_answer_can_no_longer_come_is_freed() {
        let mut bench = pipe(3);
        let (x, y) = (key(), key());
        // X is heard on tunnels 0 and 1 and closes both before it answers on either, so nothing
        // can still establish with X, and Y pairs.
        for event in [
            Event::Frame(0, None, hello(&x, 0)),
            Event::Frame(1, None, hello(&x, 1)),
            Event::Down(0),
            Event::Down(1),
            Event::Frame(2, None, hello(&y, 2)),
            Event::Frame(2, None, Frame::Ready),
        ] {
            bench.event(event);
        }
        assert_eq!(paired(&bench.pipe), Some(*y.public()));
        assert!(bench.pipe.links[&2].established());
    }
}
