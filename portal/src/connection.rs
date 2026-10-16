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

use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use http::{Method, Request, Response, StatusCode};
use portal_core::{entropy, failure::Failure};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf},
    sync::{Notify, mpsc, watch},
    task::JoinSet,
    time::Instant,
};

use crate::{
    CatchTelemetry, Catcher, CatcherTunnel, Error, OsEntropy, PitchTelemetry, Pitcher,
    PitcherTunnel, Portal, Publication, WriteTelemetry, platform::later, tunnel::H3_NO_ERROR,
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
/// How long a closed tunnel's endpoint may take to tell its peer, before delivery is reported.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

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

/// How a connection is ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closing {
    Open,
    /// Dropped: deliver what was written, then close.
    Linger,
    /// Abandoned: close every tunnel now.
    Abort,
}

#[derive(Default)]
struct Counters {
    tunnels: AtomicU64,
    refused: AtomicU64,
    live: AtomicU64,
}

/// What a connection has done so far, recorded only locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionTelemetry {
    /// Whether it has paired with a peer's connection.
    pub paired: bool,
    /// Tunnels that carried the session, in either role.
    pub tunnels: u64,
    /// Tunnels whose peer was paired elsewhere, or that this side refused.
    pub refused: u64,
    /// Tunnels open now.
    pub live: u64,
    pub writes: WriteTelemetry,
    pub pitch: PitchTelemetry,
    pub catch: CatchTelemetry,
}

/// What the connection's background shares with it.
struct Shared {
    pitcher: Pitcher,
    catcher: Mutex<Option<Arc<Catcher>>>,
    publication: Mutex<Option<Publication>>,
    /// What retired publications wrote and a stopped catcher did.
    past: Mutex<(WriteTelemetry, CatchTelemetry)>,
    counters: Counters,
    paired: AtomicBool,
    closing: watch::Sender<Closing>,
    /// Set once the pipe has stopped: no more finding.
    stopped: watch::Sender<bool>,
    /// Whether every tunnel with the peer is established and none: catch while false.
    linked: watch::Sender<bool>,
    /// Set when the pipe stops: whether every byte was delivered both ways.
    delivered: watch::Sender<Option<bool>>,
    /// The pipe broke: reads and writes fail.
    broken: AtomicBool,
    sever: Notify,
}

impl Shared {
    /// Stops publishing and polling; open tunnels go on.
    fn stop_finding(&self) {
        self.stopped.send_replace(true);
        self.replace_publication(|| None);
        if let Some(catcher) = self.catcher.lock().expect("catcher lock").take() {
            self.past
                .lock()
                .expect("telemetry lock")
                .1
                .add(catcher.telemetry());
        }
    }

    /// Retires the publication, keeping what it wrote, before `next` takes its place.
    fn replace_publication(&self, next: impl FnOnce() -> Option<Publication>) {
        let mut publication = self.publication.lock().expect("publication lock");
        if let Some(retired) = publication.take() {
            self.past
                .lock()
                .expect("telemetry lock")
                .0
                .add(retired.telemetry());
        }
        *publication = next();
    }
}

/// An open portal: a byte pipe to one other open portal of the group. Dropping it ends the
/// pipe; what was written still goes out, within `idle_timeout_seconds`, while the runtime
/// runs. `close` waits for that.
pub struct Connection {
    local: DuplexStream,
    shared: Arc<Shared>,
    delivered: watch::Receiver<Option<bool>>,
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
        let pitcher = self.pitcher(listen)?;
        let advertise = if advertise.is_empty() {
            pitcher.local_addresses().to_vec()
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
        let publication = pitcher.publish(advertise.clone())?;
        let catcher = Arc::new(self.catcher());
        let shared = Arc::new(Shared {
            pitcher,
            catcher: Mutex::new(Some(catcher.clone())),
            publication: Mutex::new(Some(publication)),
            past: Mutex::default(),
            counters: Counters::default(),
            paired: AtomicBool::new(false),
            closing: watch::channel(Closing::Open).0,
            stopped: watch::channel(false).0,
            linked: watch::channel(false).0,
            delivered: watch::channel(None).0,
            broken: AtomicBool::new(false),
            sever: Notify::new(),
        });
        let (local, far) = tokio::io::duplex(PIPE_BYTES);
        let (tunnels, found) = mpsc::channel(EVENTS);

        // The background outlives the Connection while it lingers.
        tokio::spawn(publish_and_accept(
            self.clone(),
            shared.clone(),
            advertise,
            tunnels.clone(),
        ));
        tokio::spawn(catch_while_unlinked(catcher, shared.clone(), tunnels));
        tokio::spawn(Pipe::new(session, self, shared.clone()).run(far, found));
        let delivered = shared.delivered.subscribe();
        Ok(Connection {
            local,
            shared,
            delivered,
        })
    }
}

impl Connection {
    /// The addresses the connection reads knocks at.
    pub fn local_addresses(&self) -> &[SocketAddr] {
        self.shared.pitcher.local_addresses()
    }

    pub fn telemetry(&self) -> ConnectionTelemetry {
        let shared = &self.shared;
        let writes = {
            let publication = shared.publication.lock().expect("publication lock");
            let mut writes = shared.past.lock().expect("telemetry lock").0;
            if let Some(publication) = &*publication {
                writes.add(publication.telemetry());
            }
            writes
        };
        let catch = {
            let catcher = shared.catcher.lock().expect("catcher lock");
            let mut catch = shared.past.lock().expect("telemetry lock").1;
            if let Some(catcher) = &*catcher {
                catch.add(catcher.telemetry());
            }
            catch
        };
        let counters = &shared.counters;
        ConnectionTelemetry {
            paired: shared.paired.load(Ordering::Relaxed),
            tunnels: counters.tunnels.load(Ordering::Relaxed),
            refused: counters.refused.load(Ordering::Relaxed),
            live: counters.live.load(Ordering::Relaxed),
            writes,
            pitch: shared.pitcher.telemetry(),
            catch,
        }
    }

    /// Ends the pipe and waits until every byte written has been acknowledged by the peer, and,
    /// if the peer has ended its side too, until both sides know everything arrived. Fails if
    /// `idle_timeout_seconds` pass first or the pipe breaks.
    pub async fn close(self) -> io::Result<()> {
        let mut delivered = self.delivered.clone();
        drop(self);
        match delivered
            .wait_for(Option::is_some)
            .await
            .map(|ended| *ended)
        {
            Ok(Some(true)) => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the pipe ended before every byte was delivered",
            )),
        }
    }

    /// Abandons the pipe: every tunnel closes now, and bytes not yet delivered are lost.
    pub fn abort(self) {
        self.shared.closing.send_replace(Closing::Abort);
    }

    /// Closes every tunnel the pipe has now, as a lost path would, so a test can show the pipe
    /// finds its peer again and loses nothing.
    #[doc(hidden)]
    pub fn sever_tunnels(&self) {
        self.shared.sever.notify_one();
    }

    fn broken(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "the pipe broke: its peer was lost, or the Portal retired",
        )
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.closing.send_if_modified(|closing| {
            let open = *closing == Closing::Open;
            if open {
                *closing = Closing::Linger;
            }
            open
        });
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let read = Pin::new(&mut self.local).poll_read(context, buffer);
        // A pipe that broke ends without the peer's end: that is an error, not end of file.
        if matches!(read, Poll::Ready(Ok(())))
            && buffer.filled().len() == before
            && self.shared.broken.load(Ordering::SeqCst)
        {
            return Poll::Ready(Err(self.broken()));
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
        if self.shared.broken.load(Ordering::SeqCst) {
            return Poll::Ready(Err(self.broken()));
        }
        Pin::new(&mut self.local).poll_write(context, buffer)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_flush(context)
    }

    /// Ends this side of the pipe: the peer reads the end once it has every byte before it.
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_shutdown(context)
    }
}

enum Tunnel {
    Pitched(Box<PitcherTunnel>),
    Caught(CatcherTunnel),
}

/// Keeps the publication, renewing it when it expires, and hands every tunnel the pitcher
/// accepts to the pipe.
async fn publish_and_accept(
    portal: Arc<Portal>,
    shared: Arc<Shared>,
    advertise: Vec<SocketAddr>,
    tunnels: mpsc::Sender<Tunnel>,
) {
    let retry = Duration::from_millis(portal.parameters.round_period_ms);
    let mut stopped = shared.stopped.subscribe();
    loop {
        let renew_at = shared
            .publication
            .lock()
            .expect("publication lock")
            .as_ref()
            .map_or_else(|| later(Instant::now(), retry), Publication::expires);
        tokio::select! {
            () = until(&mut stopped, |stopped| *stopped) => return,
            pitched = shared.pitcher.accept() => {
                let Some(tunnel) = pitched else { return };
                if tunnels.send(Tunnel::Pitched(Box::new(tunnel))).await.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep_until(renew_at) => {
                if !portal.is_open() || *shared.stopped.borrow() {
                    return;
                }
                // The expired publication goes first so the new one is not refused for its
                // place; renewal begins a new publication, on its own axis.
                shared.replace_publication(|| shared.pitcher.publish(advertise.clone()).ok());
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
/// A tunnel still being set up when the pipe stops finding is closed, its peer told.
async fn run_tunnel(
    id: u64,
    tunnel: Tunnel,
    events: mpsc::Sender<Event>,
    mut stopped: watch::Receiver<bool>,
) -> u64 {
    match tunnel {
        Tunnel::Caught(tunnel) => {
            let quic = tunnel.quic().clone();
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
                () = until(&mut stopped, |stopped| *stopped) => None,
            };
            let Some((send, receive)) = set_up else {
                let _ = tokio::time::timeout(CLOSE_GRACE, tunnel.finish()).await;
                return id;
            };
            let (out, outgoing) = mpsc::unbounded_channel();
            let up = Event::Up {
                id,
                out,
                quic: quic.clone(),
            };
            if events.send(up).await.is_err() {
                return id;
            }
            let (clean, finished) = tokio::join!(
                read_frames(id, Receiving::Caught(receive), &events),
                write_frames(Sending::Caught(send), outgoing),
            );
            // Both bodies ended, which each side does only once nothing is left in flight, so
            // neither side needs the other to close the tunnel.
            if clean && finished {
                let _ = tokio::time::timeout(CLOSE_GRACE, tunnel.finish()).await;
            }
            quic.closed().await;
            id
        }
        Tunnel::Pitched(mut tunnel) => {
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
                set_up = setup => set_up,
                () = until(&mut stopped, |stopped| *stopped) => None,
            };
            // The pitcher's endpoint tells the catcher before the pipe reports delivery.
            let Some((send, receive)) = set_up else {
                quic.close(H3_NO_ERROR.into(), b"");
                return id;
            };
            let (out, outgoing) = mpsc::unbounded_channel();
            let up = Event::Up {
                id,
                out,
                quic: quic.clone(),
            };
            if events.send(up).await.is_err() {
                return id;
            }
            let carry = async {
                let (clean, finished) = tokio::join!(
                    read_frames(id, Receiving::Pitched(receive), &events),
                    write_frames(Sending::Pitched(send), outgoing),
                );
                if clean && finished {
                    quic.close(H3_NO_ERROR.into(), b"");
                }
            };
            // Until it closes, h3 is driven, and a second request on one tunnel is refused.
            let serving = async { while let Ok(Some(_)) = tunnel.next_request().await {} };
            tokio::join!(carry, serving);
            quic.closed().await;
            id
        }
    }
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

/// The session's state, owned by one task.
struct Pipe {
    session: [u8; 32],
    shared: Arc<Shared>,
    portal: Arc<Portal>,
    /// How long a pair may go without a tunnel, and a dropped connection lingers.
    patience: Option<Duration>,
    peer: Option<[u8; 32]>,
    /// Whether a tunnel with the peer was ever established: the pair is then for life.
    exchanged: bool,
    links: HashMap<u64, Link>,
    current: Option<u64>,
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
}

/// How the pipe stopped.
enum Stop {
    /// Every byte was delivered both ways.
    Delivered,
    /// Abandoned, or out of time while lingering.
    Abandoned,
    /// The pair lost its peer, or the Portal retired without a tunnel.
    Broken,
}

impl Pipe {
    fn new(session: [u8; 32], portal: &Arc<Portal>, shared: Arc<Shared>) -> Self {
        let idle = portal
            .key
            .manifest()
            .settings()
            .lifecycle
            .idle_timeout_seconds;
        Self {
            session,
            shared,
            portal: portal.clone(),
            patience: (idle > 0).then(|| Duration::from_secs(idle)),
            peer: None,
            exchanged: false,
            links: HashMap::new(),
            current: None,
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
        }
    }

    async fn run(mut self, far: DuplexStream, mut found: mpsc::Receiver<Tunnel>) {
        let (mut local_read, mut local_write) = tokio::io::split(far);
        let (events_out, mut events) = mpsc::channel(EVENTS);
        let mut tunnels = JoinSet::new();
        let mut next_id = 0;
        let mut closing = self.shared.closing.subscribe();
        let mut linger_until = None;
        let mut last_progress = (0, 0, false);
        let mut rejoin_by = None;
        let mut buffer = vec![0; FRAME_BYTES];
        let retired = self.portal.clone();
        let mut retired = std::pin::pin!(async move { retired.retired().await });
        let mut is_retired = false;

        let stop = loop {
            self.pump();
            // A closed side whose bytes are all acknowledged has delivered, though the peer may
            // still be writing; once both sides ended, delivery waits for the bodies to end.
            if *closing.borrow() != Closing::Open && self.end_acked && self.peer_end.is_none() {
                self.shared.delivered.send_if_modified(|delivered| {
                    let first = delivered.is_none();
                    if first {
                        *delivered = Some(true);
                    }
                    first
                });
            }
            if self.peer_end == Some(self.received) && !self.eof {
                self.eof = true;
                let _ = local_write.shutdown().await;
            }
            self.shared
                .linked
                .send_replace(self.links.values().any(Link::established));
            self.shared
                .counters
                .live
                .store(self.links.len() as u64, Ordering::Relaxed);
            if self.finished {
                // Everything arrived both ways: no more peers are wanted, and tunnels still
                // being set up close.
                self.shared.stop_finding();
                if tunnels.is_empty() {
                    break Stop::Delivered;
                }
            }
            let has_link = self.links.values().any(Link::established);
            let lingering = *closing.borrow() == Closing::Linger;
            if lingering && !self.exchanged && self.written == 0 {
                // Nothing to deliver, and no one to deliver it to.
                break Stop::Delivered;
            }
            // A dropped pipe lingers while it makes progress: its patience runs from the last
            // byte acknowledged or received, never from the drop.
            let progress = (self.acked, self.received, self.end_acked);
            if lingering && (linger_until.is_none() || progress != last_progress) {
                linger_until = Some(
                    self.patience
                        .map(|patience| later(Instant::now(), patience)),
                );
            }
            last_progress = progress;
            // A pair that loses every tunnel has its patience to find its peer again.
            if self.exchanged && !self.finished && !has_link {
                if is_retired {
                    break Stop::Broken;
                }
                if rejoin_by.is_none() {
                    rejoin_by = Some(
                        self.patience
                            .map(|patience| later(Instant::now(), patience)),
                    );
                }
            } else {
                rejoin_by = None;
            }
            let room = WINDOW - self.outbound.len();
            let take = room.min(FRAME_BYTES);
            tokio::select! {
                biased;
                () = until(&mut closing, |closing| *closing == Closing::Abort) => break Stop::Abandoned,
                // Everything already arrived both ways when only the tunnels are left to close.
                () = sleep_until_some(linger_until.flatten()) => {
                    break if self.finished { Stop::Delivered } else { Stop::Abandoned };
                }
                () = sleep_until_some(rejoin_by.flatten()) => break Stop::Broken,
                () = &mut retired, if !is_retired => {
                    is_retired = true;
                    if !has_link {
                        break Stop::Broken;
                    }
                }
                () = self.shared.sever.notified() => {
                    for link in self.links.values() {
                        link.quic.close(SEVERED.into(), b"severed");
                    }
                }
                Some(event) = events.recv() => {
                    if let Some(bytes) = self.on_event(event) {
                        // A local side that went away just stops reading.
                        let _ = local_write.write_all(&bytes).await;
                    }
                }
                Some(done) = tunnels.join_next(), if !tunnels.is_empty() => {
                    if let Ok(id) = done {
                        self.on_down(id);
                    }
                }
                Some(tunnel) = found.recv() => {
                    let id = next_id;
                    next_id += 1;
                    self.shared.counters.tunnels.fetch_add(1, Ordering::Relaxed);
                    tunnels.spawn(run_tunnel(
                        id,
                        tunnel,
                        events_out.clone(),
                        self.shared.stopped.subscribe(),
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

        self.shared.stop_finding();
        let delivered = matches!(stop, Stop::Delivered);
        if !delivered {
            for link in self.links.values() {
                link.quic.close(SEVERED.into(), b"abandoned");
            }
        }
        if matches!(stop, Stop::Broken) {
            self.shared.broken.store(true, Ordering::SeqCst);
        }
        // The local side reads the end (an error when broken) and its writes fail.
        drop((local_read, local_write));
        self.links.clear();
        tunnels.abort_all();
        while tunnels.join_next().await.is_some() {}
        self.shared.counters.live.store(0, Ordering::Relaxed);
        if delivered {
            // The peer of every closed tunnel is told before delivery is reported, so a process
            // that exits next leaves no peer waiting for a tunnel to time out.
            let _ = tokio::time::timeout(CLOSE_GRACE, self.shared.pitcher.wait_idle()).await;
        }
        // What was already reported delivered stays delivered.
        self.shared.delivered.send_if_modified(|reported| {
            let first = reported.is_none();
            if first {
                *reported = Some(delivered);
            }
            first
        });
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
                    self.shared.paired.store(true, Ordering::Relaxed);
                    link.ours = true;
                    link.send(Frame::Accept(self.received));
                    if link.theirs {
                        self.establish(id);
                    }
                } else {
                    link.refused = true;
                    link.send(Frame::Refuse);
                    link.fin();
                    self.shared.counters.refused.fetch_add(1, Ordering::Relaxed);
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
                self.shared.counters.refused.fetch_add(1, Ordering::Relaxed);
                // Paired only by hearing this peer, never exchanging a byte: free again.
                if !self.exchanged && !self.links.values().any(Link::established) {
                    self.peer = None;
                    self.shared.paired.store(false, Ordering::Relaxed);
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
        if let Some(link) = self.links.get_mut(&id) {
            link.sent = self.acked;
        }
        if self.current.is_none() {
            self.current = Some(id);
        }
    }

    fn on_down(&mut self, id: u64) {
        self.links.remove(&id);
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
