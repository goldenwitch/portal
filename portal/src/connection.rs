//! A portal as a pipe: bytes written into a `Connection` come out of one other open portal of
//! the group, and its bytes come out of this one, whichever tunnels carry them.
//!
//! The Portal pitches and catches at once. Every tunnel either role makes carries one HTTP/3
//! request whose request and response bodies are the tunnel's two directions. Over them, two
//! connections run a small session:
//!
//! - Each connection draws a random session id and sends `Hello` on every tunnel. It pairs with
//!   the first peer session it hears and answers `Accept` with how much of that peer's stream it
//!   has received; any other session gets `Refuse`. A pair is for life, so bytes never mix
//!   between members.
//! - Bytes travel as `Data` at their stream offset on one tunnel at a time and are acknowledged
//!   with `Ack`. The writer keeps what is unacknowledged, at most `WINDOW` bytes, and resends it
//!   on the next tunnel if one fails; the reader drops what it already has.
//! - `End` carries the total, so the reader sees the end only once every byte has arrived.
//! - A side ends its HTTP/3 bodies once its own bytes and end are acknowledged and it has every
//!   byte of the peer's, so either side that has read a body's end and ended its own closes
//!   that tunnel knowing nothing is in flight either way.
//!
//! A frame is `U32(length) ‖ U8(kind) ‖ payload`. While unpaired, or paired without a live
//! tunnel, the connection keeps catching; it keeps publishing until the pipe is complete. A
//! pair that loses every tunnel for `idle_timeout_seconds` is broken: reads and writes fail.
//!
//! The connection's state is one cell: the pipe's own progress, the counters of its pitcher,
//! catcher, and every publication, and its outcome. `close` and `abort` only move the local
//! state up; the pipe decides the outcome once, from its own evidence, and `ended` follows
//! only once every task is joined, every launched write has its outcome, and every peer was
//! told.

use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use http::{Method, Request, Response, StatusCode};
use portal_core::{entropy, failure::Failure};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf},
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{
    CatchTelemetry, Catcher, CatcherTunnel, Error, OsEntropy, PitchTelemetry, Pitcher,
    PitcherTunnel, Portal, Publication, PublicationPhase, PublicationState, WriteTelemetry,
    platform::later,
    state::{Counts, Observed, Settles, Sink},
    tunnel::H3_NO_ERROR,
};

/// The most bytes written but not yet acknowledged; past it, writes wait.
const WINDOW: usize = 1 << 20;
/// The most bytes one `Data` frame carries.
const FRAME_BYTES: usize = 16 * 1024;
/// The longest frame: a kind, an offset, and a full `Data` payload.
const MAX_FRAME: usize = 1 + 8 + FRAME_BYTES;
/// The bytes the local side's pipe buffers in each direction.
const PIPE_BYTES: usize = 64 * 1024;
/// Tunnel events waiting for the pipe; past it, tunnels stop reading and QUIC's flow control
/// holds the peer back.
const EVENTS: usize = 16;
/// The QUIC error code of a tunnel closed before its pipe completed.
const SEVERED: u32 = 0x101;
/// How long teardown lets a closed tunnel's endpoint keep telling its peer. The close leaves at
/// once; this covers resending it to packets that still arrive, and bounds the wait for a
/// connection closed mid-handshake, which drains for three of its unmeasured, second-long PTOs.
const CLOSE_GRACE: Duration = Duration::from_secs(1);

const HELLO: u8 = 0;
const ACCEPT: u8 = 1;
const REFUSE: u8 = 2;
const DATA: u8 = 3;
const ACK: u8 = 4;
const END: u8 = 5;

/// One message of the session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    /// The sender's session id.
    Hello([u8; 32]),
    /// The sender pairs with this tunnel's peer and has received this much of its stream.
    Accept(u64),
    /// The sender is paired with another session.
    Refuse,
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
            Self::Hello(session) => {
                body.put_u8(HELLO);
                body.put_slice(session);
            }
            Self::Accept(received) => {
                body.put_u8(ACCEPT);
                body.put_u64(*received);
            }
            Self::Refuse => body.put_u8(REFUSE),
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
            (HELLO, 32) => Self::Hello(body[..].try_into().ok()?),
            (ACCEPT, 8) => Self::Accept(body.get_u64()),
            (REFUSE, 0) => Self::Refuse,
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
    fn push(&mut self, mut chunk: impl Buf) -> Option<Vec<Frame>> {
        while chunk.has_remaining() {
            let piece = chunk.chunk();
            self.buffer.put_slice(piece);
            let length = piece.len();
            chunk.advance(length);
        }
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

/// How far the application has closed its side of the pipe. It only moves up: every verb
/// raises it to its own level, so any interleaving of them gives the highest.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Local {
    #[default]
    Open,
    /// `shutdown`: this side's stream ended; the application still reads.
    WriteEnded,
    /// `close`, or the handle dropped: what was written still goes out, and the pipe keeps
    /// finding a peer until it stops.
    Closed,
    /// `abort`: every tunnel closes now, and bytes not yet delivered are lost.
    Aborted,
}

/// How a pipe ended, decided once from this side's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Every byte this side wrote, and its end, arrived; and so did every byte and the end of
    /// the peer's, unless the application closed first.
    Delivered,
    /// Aborted, or closed with bytes the peer never acknowledged when patience ran out.
    Abandoned,
    /// The pipe broke before it finished: reads and writes fail.
    Broken(Lost),
}

/// Why a pipe broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// The pair went `idle_timeout_seconds` without an established link.
    Peer,
    /// The Portal retired while no established link was up.
    Retired,
}

/// A connection's state: its own verbs, the pipe's progress, the counters of everything that
/// finds its peer, and its outcome. It settles once `ended` is set.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ConnectionState {
    /// The handle's own verbs, published before the pipe can act on them.
    pub local: Local,
    /// Tunnels handed to the pipe, in either role.
    pub tunnels: u64,
    /// Links on which both sides accepted; the first fixes the pair for life.
    pub established: u64,
    /// Links on which either side refused the other.
    pub refused: u64,
    /// Established links that went down.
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
    /// Summed over every publication, renewals included.
    pub writes: WriteTelemetry,
    pub pitch: PitchTelemetry,
    pub catch: CatchTelemetry,
    /// The outcome, decided before its effect.
    pub stopping: Option<End>,
    /// Set once every task is joined, every launched write has its outcome, and every peer
    /// was told.
    pub ended: Option<End>,
}

impl Settles for ConnectionState {
    fn is_settled(&self) -> bool {
        self.ended.is_some()
    }
}

/// Applies a component's counter deltas to one field of a connection's state, until it ends.
fn sink<C: Counts>(
    state: &watch::Sender<ConnectionState>,
    field: fn(&mut ConnectionState) -> &mut C,
) -> Sink<C> {
    let state = state.clone();
    Arc::new(move |delta: &C| {
        state.send_if_modified(|connection| {
            if connection.ended.is_some() {
                return false;
            }
            field(connection).add(delta);
            true
        });
    })
}

/// What the connection's background shares.
struct Shared {
    /// Taken at teardown, once every tunnel is closed.
    pitcher: Mutex<Option<Arc<Pitcher>>>,
    catcher: Mutex<Option<Arc<Catcher>>>,
    publication: Mutex<Option<Publication>>,
    /// The state of every publication made, renewed away or not, until it settles: teardown
    /// waits for each, so every write it launched has its outcome in the connection's state.
    publications: Mutex<Vec<Observed<PublicationState>>>,
    state: watch::Sender<ConnectionState>,
    /// Set once the pipe has stopped finding: no more publishing or catching.
    stopped: watch::Sender<bool>,
    /// Whether the pipe has an established link with its peer: it catches while it has none.
    linked: watch::Sender<bool>,
}

impl Shared {
    /// Stops publishing and polling; open tunnels go on.
    fn stop_finding(&self) {
        {
            let mut publication = self.publication.lock().expect("publication lock");
            self.stopped.send_replace(true);
            drop(publication.take());
        }
        drop(self.catcher.lock().expect("catcher lock").take());
    }

    /// Retires the publication, then puts `next` in its place unless finding has stopped.
    fn renew(
        &self,
        next: impl FnOnce() -> Option<Publication>,
    ) -> Option<Observed<PublicationState>> {
        let mut publication = self.publication.lock().expect("publication lock");
        // The old one goes first so the new one is not refused for its place.
        drop(publication.take());
        if *self.stopped.borrow() {
            return None;
        }
        *publication = next();
        let published = publication.as_ref().map(Publication::state);
        if let Some(published) = &published {
            let mut publications = self.publications.lock().expect("publications lock");
            publications.retain(|publication| !publication.now().is_settled());
            publications.push(published.clone());
        }
        published
    }
}

/// An open portal: a byte pipe to one other open portal of the group. `close`, `abort`, and
/// dropping it are synchronous; `state` shows how the pipe ends.
pub struct Connection {
    /// The application's half of the pipe, until it closes or aborts.
    local: Option<DuplexStream>,
    state: watch::Sender<ConnectionState>,
    addresses: Vec<SocketAddr>,
    severs: mpsc::UnboundedSender<oneshot::Sender<u64>>,
}

impl Portal {
    /// Opens a pipe to another open portal of the group: pitches from sockets bound at
    /// `listen`, publishing `advertise` (the bound addresses when empty), and catches at the
    /// same time. Bytes can be written at once; they leave once a peer is found.
    pub fn connect(
        self: &Arc<Self>,
        listen: &[SocketAddr],
        advertise: Vec<SocketAddr>,
    ) -> Result<Connection, Error> {
        let state = watch::Sender::new(ConnectionState::default());
        let pitcher = Pitcher::bind_with(
            self,
            listen,
            Some(sink(&state, |connection| &mut connection.pitch)),
        )?;
        let addresses = pitcher.local_addresses().to_vec();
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
        let session = entropy::bytes::<32>(&mut OsEntropy)
            .map_err(|_| Error::new(Failure::InvalidState, "secure entropy unavailable"))?;
        let writes = sink(&state, |connection| &mut connection.writes);
        let publication = pitcher.publish_with(advertise.clone(), Some(writes.clone()))?;
        let published = publication.state();
        let catcher = Arc::new(Catcher::with_sink(
            self,
            Some(sink(&state, |connection| &mut connection.catch)),
        ));
        let pitcher = Arc::new(pitcher);
        let shared = Arc::new(Shared {
            pitcher: Mutex::new(Some(pitcher.clone())),
            catcher: Mutex::new(Some(catcher.clone())),
            publication: Mutex::new(Some(publication)),
            publications: Mutex::new(vec![published.clone()]),
            state: state.clone(),
            stopped: watch::Sender::new(false),
            linked: watch::Sender::new(false),
        });
        let (local, far) = tokio::io::duplex(PIPE_BYTES);
        let (tunnels, found) = mpsc::channel(EVENTS);
        let (severs, orders) = mpsc::unbounded_channel();

        let finders = [
            tokio::spawn(publish_and_accept(
                self.clone(),
                shared.clone(),
                pitcher,
                Renewal {
                    advertise,
                    writes,
                    published: Some(published),
                },
                tunnels.clone(),
            )),
            tokio::spawn(catch_while_unlinked(catcher, shared.clone(), tunnels)),
        ];
        tokio::spawn(Pipe::new(session, self, shared).run(far, found, orders, finders));
        Ok(Connection {
            local: Some(local),
            state,
            addresses,
            severs,
        })
    }
}

impl Connection {
    pub fn state(&self) -> Observed<ConnectionState> {
        Observed::new(self.state.subscribe())
    }

    /// The addresses the connection reads knocks at.
    pub fn local_addresses(&self) -> &[SocketAddr] {
        &self.addresses
    }

    /// Closes the handle: every byte it wrote is read and goes out, its end follows, and the
    /// pipe acknowledges and discards whatever the peer still sends. Reads and writes fail
    /// with `NotConnected` from now on. Idempotent.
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
        self.state.send_if_modified(|state| {
            let raise = state.ended.is_none() && state.local < target;
            if raise {
                state.local = target;
            }
            raise
        });
    }

    fn is_broken(&self) -> bool {
        matches!(self.state.borrow().stopping, Some(End::Broken(_)))
    }
}

fn not_connected() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the connection was closed")
}

fn broken() -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionAborted,
        "the pipe broke: its peer was lost, or the Portal retired",
    )
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

impl AsyncRead for Connection {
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

impl AsyncWrite for Connection {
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
        if self.local.is_none() {
            return Poll::Ready(Err(not_connected()));
        }
        self.raise(Local::WriteEnded);
        let local = self.local.as_mut().expect("checked above");
        Pin::new(local).poll_shutdown(context)
    }
}

enum Tunnel {
    Pitched(Box<PitcherTunnel>),
    Caught(CatcherTunnel),
}

impl Tunnel {
    fn quic(&self) -> &quinn::Connection {
        match self {
            Self::Pitched(tunnel) => tunnel.quic(),
            Self::Caught(tunnel) => tunnel.quic(),
        }
    }
}

/// How the publication is renewed: where it is published, the sink its writes go to, and the
/// current publication's state.
struct Renewal {
    advertise: Vec<SocketAddr>,
    writes: Sink<WriteTelemetry>,
    published: Option<Observed<PublicationState>>,
}

/// Keeps the publication, renewing it once it ends, and hands every tunnel the pitcher accepts
/// to the pipe.
async fn publish_and_accept(
    portal: Arc<Portal>,
    shared: Arc<Shared>,
    pitcher: Arc<Pitcher>,
    mut renewal: Renewal,
    tunnels: mpsc::Sender<Tunnel>,
) {
    let period = i64::try_from(portal.parameters.round_period_ms).unwrap_or(i64::MAX);
    let mut published_ms = portal.clock.now_ms();
    let mut stopped = shared.stopped.subscribe();
    loop {
        // Renewal reads only the publication's phase. It waits a round period after the last
        // publish, too, so a publication that ends at once cannot make it spin; that is also
        // how long a failed renewal waits to try again.
        let renew_at = published_ms.saturating_add(period);
        let due = async {
            if let Some(published) = &mut renewal.published {
                let _ = published
                    .until(|state| state.phase != PublicationPhase::Active)
                    .await;
            }
            portal.clock.sleep_until_ms(renew_at).await;
        };
        tokio::select! {
            () = until(&mut stopped, |stopped| *stopped) => return,
            pitched = pitcher.accept() => {
                let Some(tunnel) = pitched else { return };
                if tunnels.send(Tunnel::Pitched(Box::new(tunnel))).await.is_err() {
                    return;
                }
            }
            () = due => {
                if !portal.is_open() {
                    return;
                }
                // Renewal begins a new publication, on its own axis.
                renewal.published = shared.renew(|| {
                    pitcher
                        .publish_with(renewal.advertise.clone(), Some(renewal.writes.clone()))
                        .ok()
                });
                published_ms = portal.clock.now_ms();
            }
        }
    }
}

/// Catches while the pipe has no established tunnel with its peer, and hands each tunnel to
/// the pipe.
async fn catch_while_unlinked(
    catcher: Arc<Catcher>,
    shared: Arc<Shared>,
    tunnels: mpsc::Sender<Tunnel>,
) {
    let mut linked = shared.linked.subscribe();
    let mut stopped = shared.stopped.subscribe();
    loop {
        tokio::select! {
            () = until(&mut stopped, |stopped| *stopped) => return,
            () = until(&mut linked, |linked| !*linked) => {}
        }
        tokio::select! {
            () = until(&mut stopped, |stopped| *stopped) => return,
            () = until(&mut linked, |linked| *linked) => {}
            caught = catcher.catch() => match caught {
                Ok(tunnel) => {
                    if tunnels.send(Tunnel::Caught(tunnel)).await.is_err() {
                        return;
                    }
                }
                // The Portal retired.
                Err(_) => return,
            },
        }
    }
}

/// What one tunnel's task tells the pipe.
enum Event {
    Up {
        id: u64,
        out: mpsc::UnboundedSender<Outgoing>,
        quic: quinn::Connection,
    },
    Frame(u64, Frame),
    /// The tunnel failed: its frames stop.
    Down(u64),
}

enum Outgoing {
    Frame(Frame),
    /// End this side's body.
    Fin,
}

/// Runs one tunnel: sets up its HTTP/3 request, then carries frames both ways until it closes.
/// A caught tunnel always ends by telling the pitcher, within the grace; a pitched one once its
/// connection has closed.
async fn run_tunnel(
    id: u64,
    tunnel: Tunnel,
    events: mpsc::Sender<Event>,
    mut stopped: watch::Receiver<bool>,
    budget: Duration,
) -> u64 {
    match tunnel {
        Tunnel::Caught(tunnel) => {
            carry_caught(id, &tunnel, &events, &mut stopped).await;
            let _ = tokio::time::timeout(CLOSE_GRACE, tunnel.finish()).await;
        }
        Tunnel::Pitched(tunnel) => {
            let quic = tunnel.quic().clone();
            carry_pitched(id, *tunnel, &events, &mut stopped, budget).await;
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
    events: &mpsc::Sender<Event>,
    stopped: &mut watch::Receiver<bool>,
) {
    let quic = tunnel.quic();
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("https://{}/", tunnel.remote_address()))
        .body(())
        .expect("a request to the pitcher's address");
    let mut sender = tunnel.sender();
    let setup = async move {
        let (send, mut receive) = sender.send_request(request).await.ok()?.split();
        // The pitcher's answer shows it completed the handshake and holds the tunnel too.
        match receive.recv_response().await {
            Ok(response) if response.status() == StatusCode::OK => Some((send, receive)),
            _ => None,
        }
    };
    let set_up = tokio::select! {
        set_up = setup => set_up,
        () = until(stopped, |stopped| *stopped) => None,
    };
    let Some((send, receive)) = set_up else {
        return;
    };
    let (out, outgoing) = mpsc::unbounded_channel();
    let up = Event::Up {
        id,
        out,
        quic: quic.clone(),
    };
    if events.send(up).await.is_err() {
        quic.close(SEVERED.into(), b"ended");
        return;
    }
    let (clean, finished) = tokio::join!(
        read_frames(id, Receiving::Caught(receive), events),
        write_frames(Sending::Caught(send), outgoing),
    );
    // Both bodies ended, which each side does only once nothing is left in flight, so neither
    // side needs the other to close the tunnel. Otherwise the link is lost.
    if !(clean && finished) {
        quic.close(SEVERED.into(), b"lost");
    }
}

/// A pitched tunnel's request, which must come within the handshake budget, and its frames
/// both ways. The connection is closed when it returns.
async fn carry_pitched(
    id: u64,
    mut tunnel: PitcherTunnel,
    events: &mpsc::Sender<Event>,
    stopped: &mut watch::Receiver<bool>,
    budget: Duration,
) {
    let quic = tunnel.quic().clone();
    let setup = async {
        let (_, stream) = tunnel.next_request().await.ok().flatten()?;
        let (mut send, receive) = stream.split();
        let accepted = Response::builder()
            .status(StatusCode::OK)
            .body(())
            .expect("a status alone makes a response");
        send.send_response(accepted).await.ok()?;
        Some((send, receive))
    };
    let set_up = tokio::select! {
        set_up = tokio::time::timeout(budget, setup) => set_up.ok().flatten(),
        () = until(stopped, |stopped| *stopped) => None,
    };
    let Some((send, receive)) = set_up else {
        quic.close(H3_NO_ERROR.into(), b"");
        return;
    };
    let (out, outgoing) = mpsc::unbounded_channel();
    let up = Event::Up {
        id,
        out,
        quic: quic.clone(),
    };
    if events.send(up).await.is_err() {
        quic.close(SEVERED.into(), b"ended");
        return;
    }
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
    // Until it closes, h3 is driven, and a second request on one tunnel is refused.
    let serving = async { while let Ok(Some(_)) = tunnel.next_request().await {} };
    tokio::join!(carry, serving);
}

type ClientReceive = h3::client::RequestStream<h3_quinn::RecvStream, Bytes>;
type ServerReceive = h3::server::RequestStream<h3_quinn::RecvStream, Bytes>;
type ClientSend = h3::client::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>;
type ServerSend = h3::server::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>;

enum Receiving {
    Caught(ClientReceive),
    Pitched(ServerReceive),
}

enum Sending {
    Caught(ClientSend),
    Pitched(ServerSend),
}

/// Reads one tunnel's frames into the pipe. Returns whether the body ended cleanly; a tunnel
/// that fails is reported at once, so the pipe can move to another.
async fn read_frames(id: u64, mut receiving: Receiving, events: &mpsc::Sender<Event>) -> bool {
    let mut decoder = Decoder::default();
    let clean = loop {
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
                None => break false,
            },
            Ok(None) => break decoder.buffer.is_empty(),
            Err(_) => break false,
        }
    };
    if !clean {
        let _ = events.send(Event::Down(id)).await;
    }
    clean
}

fn copy(mut chunk: impl Buf) -> Bytes {
    chunk.copy_to_bytes(chunk.remaining())
}

/// Writes the pipe's frames to one tunnel. Returns whether this side's body ended.
async fn write_frames(
    mut sending: Sending,
    mut outgoing: mpsc::UnboundedReceiver<Outgoing>,
) -> bool {
    while let Some(item) = outgoing.recv().await {
        let sent = match (&mut sending, item) {
            (Sending::Caught(stream), Outgoing::Frame(frame)) => {
                stream.send_data(frame.encode()).await
            }
            (Sending::Pitched(stream), Outgoing::Frame(frame)) => {
                stream.send_data(frame.encode()).await
            }
            (Sending::Caught(stream), Outgoing::Fin) => return stream.finish().await.is_ok(),
            (Sending::Pitched(stream), Outgoing::Fin) => return stream.finish().await.is_ok(),
        };
        if sent.is_err() {
            return false;
        }
    }
    false
}

/// One tunnel as the pipe sees it.
struct Link {
    out: mpsc::UnboundedSender<Outgoing>,
    quic: quinn::Connection,
    /// The session that said hello on it.
    peer: Option<[u8; 32]>,
    /// This side accepted the peer.
    ours: bool,
    /// The peer accepted this side.
    theirs: bool,
    refused: bool,
    /// How far this side's stream has been sent on it.
    sent: u64,
    end_sent: bool,
    /// This side's body on it has ended.
    fin_sent: bool,
}

impl Link {
    fn established(&self) -> bool {
        self.ours && self.theirs && !self.refused
    }

    fn send(&self, frame: Frame) {
        let _ = self.out.send(Outgoing::Frame(frame));
    }

    fn fin(&mut self) {
        if !self.fin_sent {
            self.fin_sent = true;
            let _ = self.out.send(Outgoing::Fin);
        }
    }
}

/// The pipe's own fields of the connection's state.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Progress {
    tunnels: u64,
    established: u64,
    refused: u64,
    lost: u64,
    written: u64,
    acked: u64,
    received: u64,
    local_ended: bool,
    end_acked: bool,
    peer_ended: bool,
}

/// Publishes `ended` when the pipe's task ends, however it ends: the outcome it decided, or
/// `Abandoned` if it was dropped first.
struct Ending(watch::Sender<ConnectionState>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.send_if_modified(|state| {
            if state.ended.is_some() {
                return false;
            }
            state.ended = Some(*state.stopping.get_or_insert(End::Abandoned));
            true
        });
    }
}

/// The session's state, owned by one task.
struct Pipe {
    session: [u8; 32],
    shared: Arc<Shared>,
    portal: Arc<Portal>,
    /// How long a pair may go without a tunnel, and a closed connection lingers without
    /// progress.
    patience: Option<Duration>,
    /// How long a pitched tunnel may take to send its request.
    budget: Duration,
    peer: Option<[u8; 32]>,
    /// Whether a tunnel with the peer was ever established: the pair is then for life.
    exchanged: bool,
    links: HashMap<u64, Link>,
    current: Option<u64>,
    /// The connection of every tunnel whose task runs, set up or not.
    connections: HashMap<u64, quinn::Connection>,
    /// This side's stream from `acked` to `written`, kept until acknowledged.
    outbound: BytesMut,
    acked: u64,
    written: u64,
    local_ended: bool,
    end_acked: bool,
    /// How much of the peer's stream has arrived, and how much of that was acknowledged.
    received: u64,
    acknowledged: u64,
    acknowledged_end: bool,
    /// An acknowledgement may have been lost: resend it.
    ack_due: bool,
    peer_end: Option<u64>,
    eof: bool,
    finished: bool,
    /// Tunnels handed to the pipe, which also numbers them.
    tunnels: u64,
    established: u64,
    refused: u64,
    lost: u64,
    published: Option<Progress>,
}

impl Pipe {
    fn new(session: [u8; 32], portal: &Arc<Portal>, shared: Arc<Shared>) -> Self {
        let lifecycle = portal.key.manifest().settings().lifecycle;
        let idle = lifecycle.idle_timeout_seconds;
        Self {
            session,
            shared,
            portal: portal.clone(),
            patience: (idle > 0).then(|| Duration::from_secs(idle)),
            budget: Duration::from_secs(lifecycle.handshake_budget_seconds),
            peer: None,
            exchanged: false,
            links: HashMap::new(),
            current: None,
            connections: HashMap::new(),
            outbound: BytesMut::new(),
            acked: 0,
            written: 0,
            local_ended: false,
            end_acked: false,
            received: 0,
            acknowledged: 0,
            acknowledged_end: false,
            ack_due: false,
            peer_end: None,
            eof: false,
            finished: false,
            tunnels: 0,
            established: 0,
            refused: 0,
            lost: 0,
            published: None,
        }
    }

    async fn run(
        mut self,
        far: DuplexStream,
        mut found: mpsc::Receiver<Tunnel>,
        mut severs: mpsc::UnboundedReceiver<oneshot::Sender<u64>>,
        finders: [JoinHandle<()>; 2],
    ) {
        let ending = Ending(self.shared.state.clone());
        let mut state = self.shared.state.subscribe();
        let (mut local_read, mut local_write) = tokio::io::split(far);
        let (events_out, mut events) = mpsc::channel(EVENTS);
        let mut tunnels = JoinSet::new();
        let mut linger_until = None;
        let mut last_progress = (0, 0, false);
        let mut rejoin_by = None;
        let mut buffer = vec![0; FRAME_BYTES];
        // At most one chunk of the peer's bytes waits for the application; meanwhile tunnels
        // stop being read, and QUIC's flow control holds the peer back.
        let mut pending: Option<Bytes> = None;
        // Whether the application's half still takes the peer's bytes.
        let mut delivering = true;
        let mut waiting: Vec<oneshot::Sender<u64>> = Vec::new();
        let retired = self.portal.clone();
        let mut retired = std::pin::pin!(async move { retired.retired().await });
        let mut is_retired = false;

        let end = loop {
            // Published before pump sends anything and before any delivery.
            self.publish();
            let local = state.borrow_and_update().local;
            if local == Local::Aborted {
                break End::Abandoned;
            }
            if !waiting.is_empty() && self.has_link() {
                let severed = self.sever();
                for reply in waiting.drain(..) {
                    let _ = reply.send(severed);
                }
            }
            self.pump();
            if self.peer_end == Some(self.received) && !self.eof && pending.is_none() {
                self.eof = true;
                let _ = local_write.shutdown().await;
            }
            let has_link = self.has_link();
            self.shared.linked.send_if_modified(|linked| {
                let changed = *linked != has_link;
                *linked = has_link;
                changed
            });
            if self.finished {
                // Everything arrived both ways: no more peers are wanted, and tunnels still
                // being set up close.
                self.shared.stop_finding();
                if tunnels.is_empty() && pending.is_none() {
                    break End::Delivered;
                }
            }
            if local >= Local::Closed && self.local_ended && self.written == 0 && !self.exchanged {
                // Nothing to deliver, and no one to deliver it to.
                break End::Delivered;
            }
            // A closed pipe lingers while it makes progress: its patience runs from the last
            // byte acknowledged or received, never from the close.
            let progress = (self.acked, self.received, self.end_acked);
            if local == Local::Closed && (linger_until.is_none() || progress != last_progress) {
                linger_until = Some(
                    self.patience
                        .map(|patience| later(Instant::now(), patience)),
                );
            }
            last_progress = progress;
            // A pair that loses every tunnel has its patience to find its peer again.
            if self.exchanged && !self.finished && !has_link {
                if rejoin_by.is_none() {
                    rejoin_by = Some(
                        self.patience
                            .map(|patience| later(Instant::now(), patience)),
                    );
                }
            } else {
                rejoin_by = None;
            }
            if is_retired && !has_link && !self.finished {
                break self.unreachable(local, Lost::Retired);
            }
            let room = WINDOW - self.outbound.len();
            let take = room.min(FRAME_BYTES);
            tokio::select! {
                biased;
                () = until(&mut state, |state| state.local > local) => {}
                () = sleep_until_some(linger_until.flatten()) => {
                    break if self.end_acked { End::Delivered } else { End::Abandoned };
                }
                () = sleep_until_some(rejoin_by.flatten()) => {
                    break self.unreachable(local, Lost::Peer);
                }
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
                        // The application closed its half: the pipe still acknowledges what
                        // arrives, and discards it.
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
                Some(tunnel) = found.recv() => {
                    let id = self.tunnels;
                    self.tunnels += 1;
                    self.connections.insert(id, tunnel.quic().clone());
                    tunnels.spawn(run_tunnel(
                        id,
                        tunnel,
                        events_out.clone(),
                        self.shared.stopped.subscribe(),
                        self.budget,
                    ));
                }
                read = local_read.read(&mut buffer[..take]), if !self.local_ended && take > 0 => {
                    match read {
                        Ok(0) | Err(_) => self.local_ended = true,
                        Ok(length) => {
                            self.outbound.put_slice(&buffer[..length]);
                            self.written += length as u64;
                        }
                    }
                }
            }
        };

        // 1. The outcome, before the halves drop, so a broken pipe never reads as an end.
        self.publish();
        self.shared.state.send_if_modified(|state| {
            let decide = state.ended.is_none() && state.stopping.is_none();
            if decide {
                state.stopping = Some(end);
            }
            decide
        });
        // 2. No more finding.
        self.shared.stop_finding();
        // 3. Every tunnel still open closes, linked or not; a pipe that finished has none left.
        for connection in self.connections.values() {
            connection.close(SEVERED.into(), b"ended");
        }
        self.links.clear();
        self.current = None;
        // 4. The application reads what is buffered, then the end (an error when broken), and
        // its writes fail.
        drop((local_read, local_write, pending));
        // 5. Tasks waiting to hand the pipe a tunnel or an event return.
        drop((found, events, events_out, severs, waiting));
        // 6. The finders stop with finding, so no publication is made after this.
        for finder in finders {
            let _ = finder.await;
        }
        // 7. Every write any publication launched has its outcome, aborted or not: each obeys
        // its request deadline, so the writes in the final state add up.
        let publications =
            std::mem::take(&mut *self.shared.publications.lock().expect("publications lock"));
        let written = async {
            for mut publication in publications {
                publication.settled().await;
            }
        };
        // 8 and 9. Every tunnel, then the pitcher, tells its peer within the grace, unless the
        // pipe is aborted.
        let told = async {
            let telling = async {
                while tunnels.join_next().await.is_some() {}
                let pitcher = self.shared.pitcher.lock().expect("pitcher lock").take();
                if let Some(pitcher) = pitcher {
                    let _ = tokio::time::timeout(CLOSE_GRACE, pitcher.wait_idle()).await;
                }
            };
            tokio::select! {
                () = telling => {}
                () = until(&mut state, |state| state.local == Local::Aborted) => {}
            }
        };
        tokio::join!(written, told);
        drop(tunnels);
        drop(self.shared.pitcher.lock().expect("pitcher lock").take());
        // 10. Ended.
        drop(ending);
    }

    /// Publishes the pipe's own fields if they changed.
    fn publish(&mut self) {
        let progress = Progress {
            tunnels: self.tunnels,
            established: self.established,
            refused: self.refused,
            lost: self.lost,
            written: self.written,
            acked: self.acked,
            received: self.received,
            local_ended: self.local_ended,
            end_acked: self.end_acked,
            peer_ended: self.peer_end == Some(self.received),
        };
        if self.published == Some(progress) {
            return;
        }
        self.published = Some(progress);
        self.shared.state.send_if_modified(|state| {
            if state.ended.is_some() {
                return false;
            }
            state.tunnels = progress.tunnels;
            state.established = progress.established;
            state.refused = progress.refused;
            state.lost = progress.lost;
            state.written = progress.written;
            state.acked = progress.acked;
            state.received = progress.received;
            state.local_ended = progress.local_ended;
            state.end_acked = progress.end_acked;
            state.peer_ended = progress.peer_ended;
            true
        });
    }

    fn has_link(&self) -> bool {
        self.links.values().any(Link::established)
    }

    /// How a pipe that can no longer reach its peer ends: a closed one whose every byte and end
    /// were acknowledged owed nothing more, as when its linger runs out; any other breaks.
    fn unreachable(&self, local: Local, lost: Lost) -> End {
        if local >= Local::Closed && self.end_acked {
            End::Delivered
        } else {
            End::Broken(lost)
        }
    }

    /// Closes every established link, as a lost path would; returns how many.
    fn sever(&mut self) -> u64 {
        let severed: Vec<u64> = self
            .links
            .iter()
            .filter(|(_, link)| link.established())
            .map(|(id, _)| *id)
            .collect();
        for id in &severed {
            if let Some(link) = self.links.get(id) {
                link.quic.close(SEVERED.into(), b"severed");
            }
            self.on_down(*id);
        }
        severed.len() as u64
    }

    /// Applies one tunnel event; returns the peer's new bytes to deliver.
    fn on_event(&mut self, event: Event) -> Option<Bytes> {
        match event {
            Event::Up { id, out, quic } => {
                let link = Link {
                    out,
                    quic,
                    peer: None,
                    ours: false,
                    theirs: false,
                    refused: false,
                    sent: 0,
                    end_sent: false,
                    fin_sent: false,
                };
                link.send(Frame::Hello(self.session));
                self.links.insert(id, link);
                None
            }
            Event::Down(id) => {
                self.on_down(id);
                None
            }
            Event::Frame(id, frame) => match self.on_frame(id, frame) {
                Ok(bytes) => bytes,
                Err(()) => {
                    // A peer that breaks the session loses the tunnel.
                    if let Some(link) = self.links.get(&id) {
                        link.quic.close(SEVERED.into(), b"session");
                    }
                    self.on_down(id);
                    None
                }
            },
        }
    }

    fn on_frame(&mut self, id: u64, frame: Frame) -> Result<Option<Bytes>, ()> {
        let Some(link) = self.links.get_mut(&id) else {
            return Ok(None);
        };
        match frame {
            Frame::Hello(session) => {
                if link.peer.is_some() {
                    return Err(());
                }
                link.peer = Some(session);
                let acceptable =
                    session != self.session && self.peer.is_none_or(|peer| peer == session);
                if acceptable {
                    self.peer = Some(session);
                    link.ours = true;
                    link.send(Frame::Accept(self.received));
                    if link.theirs {
                        self.establish(id);
                    }
                } else {
                    link.refused = true;
                    link.send(Frame::Refuse);
                    link.fin();
                    self.refused += 1;
                }
                Ok(None)
            }
            Frame::Accept(received) => {
                if link.theirs || link.peer.is_none() || link.refused {
                    return Err(());
                }
                link.theirs = true;
                if link.ours {
                    self.on_ack(received, false)?;
                    self.establish(id);
                }
                Ok(None)
            }
            Frame::Refuse => {
                if link.refused {
                    return Ok(None);
                }
                link.refused = true;
                link.fin();
                self.refused += 1;
                // Paired only by hearing this peer, never exchanging a byte: free again.
                if !self.exchanged && !self.has_link() {
                    self.peer = None;
                }
                Ok(None)
            }
            Frame::Data(offset, bytes) => {
                if !link.established() || offset > self.received {
                    return Err(());
                }
                let skip = (self.received - offset) as usize;
                if skip >= bytes.len() {
                    // Resent: the acknowledgement that covered it may have been lost.
                    self.ack_due = true;
                    return Ok(None);
                }
                if self
                    .peer_end
                    .is_some_and(|end| offset + bytes.len() as u64 > end)
                {
                    return Err(());
                }
                let fresh = bytes.slice(skip..);
                self.received += fresh.len() as u64;
                Ok(Some(fresh))
            }
            Frame::Ack { received, ended } => {
                if !link.established() {
                    return Err(());
                }
                self.on_ack(received, ended)?;
                Ok(None)
            }
            Frame::End(total) => {
                if !link.established()
                    || total < self.received
                    || self.peer_end.is_some_and(|end| end != total)
                {
                    return Err(());
                }
                self.peer_end = Some(total);
                self.ack_due = true;
                Ok(None)
            }
        }
    }

    fn on_ack(&mut self, received: u64, ended: bool) -> Result<(), ()> {
        if received > self.written {
            return Err(());
        }
        if received > self.acked {
            self.outbound.advance((received - self.acked) as usize);
            self.acked = received;
        }
        if ended && self.local_ended && received == self.written {
            self.end_acked = true;
        }
        Ok(())
    }

    fn establish(&mut self, id: u64) {
        self.exchanged = true;
        self.established += 1;
        if let Some(link) = self.links.get_mut(&id) {
            link.sent = self.acked;
        }
        if self.current.is_none() {
            self.current = Some(id);
        }
    }

    fn on_down(&mut self, id: u64) {
        if self
            .links
            .remove(&id)
            .is_some_and(|link| link.established())
        {
            self.lost += 1;
        }
        if self.current == Some(id) {
            self.current = None;
        }
    }

    /// Sends what is due: this side's unsent bytes and end on the current tunnel, an
    /// acknowledgement of what arrived, and the ends of the bodies once everything has.
    fn pump(&mut self) {
        if self
            .current
            .is_none_or(|id| !self.links.get(&id).is_some_and(Link::established))
        {
            // Failing over resends everything not yet acknowledged.
            self.current = self
                .links
                .iter()
                .find(|(_, link)| link.established())
                .map(|(id, _)| *id);
            if let Some(link) = self.current.and_then(|id| self.links.get_mut(&id)) {
                link.sent = self.acked;
                link.end_sent = false;
                // The last acknowledgement may have been lost with the old tunnel.
                self.ack_due = true;
            }
        }
        if let Some(link) = self.current.and_then(|id| self.links.get_mut(&id)) {
            link.sent = link.sent.max(self.acked);
            while link.sent < self.written {
                let start = (link.sent - self.acked) as usize;
                let end = (start + FRAME_BYTES).min(self.outbound.len());
                let bytes = Bytes::copy_from_slice(&self.outbound[start..end]);
                link.send(Frame::Data(link.sent, bytes));
                link.sent += (end - start) as u64;
            }
            if self.local_ended && !link.end_sent {
                link.send(Frame::End(self.written));
                link.end_sent = true;
            }
            let ended = self.peer_end == Some(self.received);
            if self.ack_due
                || self.received > self.acknowledged
                || (ended && !self.acknowledged_end)
            {
                link.send(Frame::Ack {
                    received: self.received,
                    ended,
                });
                self.acknowledged = self.received;
                self.acknowledged_end = ended;
                self.ack_due = false;
            }
        }
        if self.local_ended && self.end_acked && self.acknowledged_end {
            self.finished = true;
            // Each body ends once its tunnel is settled, the final acknowledgement repeated on
            // it, so a tunnel that came up late is not left waiting for the other side's end.
            for link in self.links.values_mut() {
                if link.fin_sent || !(link.established() || link.refused) {
                    continue;
                }
                if link.established() {
                    link.send(Frame::Ack {
                        received: self.received,
                        ended: true,
                    });
                }
                link.fin();
            }
        }
    }
}

/// Resolves once `value` satisfies `condition`, or never if its sender is gone.
async fn until<T>(value: &mut watch::Receiver<T>, condition: impl FnMut(&T) -> bool) {
    if value.wait_for(condition).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn sleep_until_some(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_across_any_chunking() {
        let frames = vec![
            Frame::Hello([7; 32]),
            Frame::Accept(42),
            Frame::Refuse,
            Frame::Data(9, Bytes::from_static(b"hello")),
            Frame::Data(0, Bytes::from(vec![3; FRAME_BYTES])),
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
        let short_hello = [0, 0, 0, 2, HELLO, 1];
        let empty_data = [0, 0, 0, 9, DATA, 0, 0, 0, 0, 0, 0, 0, 0];
        let bad_ack = [0, 0, 0, 10, ACK, 0, 0, 0, 0, 0, 0, 0, 1, 2];
        for body in [
            &oversized[..],
            &empty,
            &unknown,
            &short_hello,
            &empty_data,
            &bad_ack,
        ] {
            assert!(Decoder::default().push(body).is_none(), "{body:?}");
        }
    }
}
