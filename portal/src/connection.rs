//! A portal as a pipe: bytes written into a `Connection` come out of the group's other open
//! portals, and theirs come out of it, whichever tunnels carry them.
//!
//! The Portal pitches and catches at once. Every tunnel either role makes carries one HTTP/3
//! request whose request and response bodies are the two directions of the pipe. A portal
//! writes on one tunnel at a time and reads from all of them, so two members that open a
//! tunnel to each other from both sides still see each other's bytes in order. It knocks only
//! while it has no live tunnel, so it finds a peer again when its tunnels fail, and it keeps
//! publishing and polling for as long as the connection is open.
//!
//! Each body is a run of frames, `U32(length) ‖ bytes`, ended by `U32(0)` when that side is
//! done writing. The pitcher ends its HTTP/3 response only after it has read the catcher's
//! end, so a catcher that reads the response's end knows every byte arrived both ways, and
//! closes the tunnel. Ending the pipe never waits on the peer, so either side can finish
//! first.

use std::{
    collections::HashSet,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use http::{Method, Request, Response, StatusCode};
use portal_core::failure::Failure;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf},
    sync::{mpsc, watch},
    task::JoinSet,
};

use crate::{
    CatchTelemetry, Catcher, CatcherTunnel, Error, PitchTelemetry, Pitcher, PitcherTunnel, Portal,
    Publication, WriteTelemetry,
};

/// The bytes a pipe buffers in each direction before a writer waits.
const PIPE_BYTES: usize = 64 * 1024;
/// The most bytes one frame carries.
const FRAME_BYTES: usize = 16 * 1024;
/// The most frames waiting for the local side to read them; past it, tunnels stop reading and
/// QUIC's flow control holds the peer back.
const INBOUND_FRAMES: usize = 16;
/// The frame that ends a side of the pipe.
const END: [u8; 4] = [0; 4];

type ClientSend = h3::client::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>;
type ServerSend = h3::server::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>;

/// The sending half of one tunnel's pipe.
enum Sink {
    Caught(ClientSend),
    /// A pitcher's half, with whether the catcher's end has been read.
    Pitched(ServerSend, watch::Receiver<bool>),
}

impl Sink {
    async fn send(&mut self, frame: Bytes) -> bool {
        match self {
            Self::Caught(stream) => stream.send_data(frame).await.is_ok(),
            Self::Pitched(stream, _) => stream.send_data(frame).await.is_ok(),
        }
    }

    /// Sends this side's end, then ends the HTTP/3 body: at once for a catcher, and for a
    /// pitcher once it has read the catcher's end, which tells the catcher every byte arrived.
    async fn end(mut self) {
        if !self.send(Bytes::from_static(&END)).await {
            return;
        }
        let _ = match self {
            Self::Caught(mut stream) => stream.finish().await,
            Self::Pitched(mut stream, mut read_end) => {
                let _ = read_end.wait_for(|read| *read).await;
                stream.finish().await
            }
        };
    }
}

/// What a tunnel's receiving half reports to the pipe.
enum Inbound {
    Opened(u64),
    Data(Bytes),
    /// The peer ended its side on this tunnel.
    Ended(u64),
    /// The tunnel failed before the peer ended its side.
    Failed(u64),
}

/// Splits a body into frames.
#[derive(Default)]
struct Frames {
    buffer: BytesMut,
    ended: bool,
}

enum Frame {
    Data(Bytes),
    End,
}

impl Frames {
    /// The frames `chunk` completes, or `None` for a body that breaks the framing.
    fn push(&mut self, mut chunk: impl Buf) -> Option<Vec<Frame>> {
        self.buffer.put(chunk.copy_to_bytes(chunk.remaining()));
        let mut frames = Vec::new();
        while self.buffer.len() >= 4 {
            if self.ended {
                return None;
            }
            let length = u32::from_be_bytes(self.buffer[..4].try_into().expect("4 bytes")) as usize;
            if length == 0 {
                self.buffer.advance(4);
                self.ended = true;
                frames.push(Frame::End);
                continue;
            }
            if length > FRAME_BYTES {
                return None;
            }
            if self.buffer.len() < 4 + length {
                break;
            }
            self.buffer.advance(4);
            frames.push(Frame::Data(self.buffer.split_to(length).freeze()));
        }
        Some(frames)
    }
}

fn frame(bytes: &[u8]) -> Bytes {
    let mut frame = BytesMut::with_capacity(4 + bytes.len());
    frame.put_u32(bytes.len() as u32);
    frame.put_slice(bytes);
    frame.freeze()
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
    live: AtomicU64,
}

/// What a connection has done so far, recorded only locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionTelemetry {
    /// Tunnels that carried a pipe, in either role.
    pub tunnels: u64,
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
    counters: Counters,
    closing: watch::Sender<Closing>,
    /// Set once every tunnel has closed after the connection did.
    closed: watch::Sender<bool>,
}

impl Shared {
    /// Stops publishing and polling; open tunnels go on.
    fn stop_finding(&self) {
        self.publication.lock().expect("publication lock").take();
        self.catcher.lock().expect("catcher lock").take();
    }
}

/// An open portal: a byte pipe to the group's other open portals. Dropping it ends the pipe;
/// what was written still goes out over the tunnels open then, within `idle_timeout_seconds`,
/// while the runtime runs. `close` waits for that.
pub struct Connection {
    local: DuplexStream,
    shared: Arc<Shared>,
    closed: watch::Receiver<bool>,
}

impl Portal {
    /// Opens a pipe to the group's other portals: pitches from sockets bound at `listen`,
    /// publishing `advertise` (the bound addresses when empty), and catches at the same time.
    /// Bytes can be written at once; they leave when the first tunnel is ready.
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
        let publication = pitcher.publish(advertise.clone())?;
        let shared = Arc::new(Shared {
            pitcher,
            catcher: Mutex::new(Some(Arc::new(self.catcher()))),
            publication: Mutex::new(Some(publication)),
            counters: Counters::default(),
            closing: watch::channel(Closing::Open).0,
            closed: watch::channel(false).0,
        });
        let (local, far) = tokio::io::duplex(PIPE_BYTES);
        let (far_read, far_write) = tokio::io::split(far);
        let (sinks, sink_queue) = mpsc::unbounded_channel();
        let (inbound, inbound_queue) = mpsc::channel(INBOUND_FRAMES);

        // The background outlives the Connection while it lingers.
        tokio::spawn(send(far_read, sink_queue, shared.closing.subscribe()));
        tokio::spawn(receive(far_write, inbound_queue));
        tokio::spawn(gather(
            self.clone(),
            shared.clone(),
            advertise,
            sinks,
            inbound,
        ));
        let closed = shared.closed.subscribe();
        Ok(Connection {
            local,
            shared,
            closed,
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
        let writes = shared
            .publication
            .lock()
            .expect("publication lock")
            .as_ref()
            .map(Publication::telemetry);
        let catch = shared
            .catcher
            .lock()
            .expect("catcher lock")
            .as_ref()
            .map(|catcher| catcher.telemetry());
        ConnectionTelemetry {
            tunnels: shared.counters.tunnels.load(Ordering::Relaxed),
            live: shared.counters.live.load(Ordering::Relaxed),
            writes: writes.unwrap_or_default(),
            pitch: shared.pitcher.telemetry(),
            catch: catch.unwrap_or_default(),
        }
    }

    /// Ends the pipe and waits until every byte written has been delivered and every tunnel
    /// has closed, or `idle_timeout_seconds` have passed.
    pub async fn close(self) {
        let mut closed = self.closed.clone();
        drop(self);
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// Abandons the pipe: every tunnel closes now, and bytes not yet delivered are lost.
    pub fn abort(self) {
        self.shared.closing.send_replace(Closing::Abort);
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
        Pin::new(&mut self.local).poll_read(context, buffer)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.local).poll_write(context, buffer)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_flush(context)
    }

    /// Ends this side of the pipe: every tunnel is told no more bytes follow.
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_shutdown(context)
    }
}

enum Tunnel {
    Pitched(Box<PitcherTunnel>),
    Caught(CatcherTunnel),
}

/// Collects tunnels from both roles: the pitcher's always, the catcher's while no tunnel is
/// live. Renews the publication when it expires. Once the connection closes, stops finding
/// and lets the open tunnels finish.
async fn gather(
    portal: Arc<Portal>,
    shared: Arc<Shared>,
    advertise: Vec<SocketAddr>,
    sinks: mpsc::UnboundedSender<Sink>,
    inbound: mpsc::Sender<Inbound>,
) {
    let linger = Duration::from_secs(
        portal
            .key
            .manifest()
            .settings()
            .lifecycle
            .idle_timeout_seconds,
    );
    let mut closing = shared.closing.subscribe();
    let (closed, mut closings) = mpsc::unbounded_channel();
    let mut tunnels = JoinSet::new();
    let mut next_id = 0;
    let counters = &shared.counters;
    while *closing.borrow() == Closing::Open {
        let expires = shared
            .publication
            .lock()
            .expect("publication lock")
            .as_ref()
            .map(Publication::expires);
        let catcher = shared.catcher.lock().expect("catcher lock").clone();
        let live = counters.live.load(Ordering::Relaxed);
        let tunnel = tokio::select! {
            pitched = shared.pitcher.accept() => match pitched {
                Some(tunnel) => Tunnel::Pitched(Box::new(tunnel)),
                None => break,
            },
            caught = catch(catcher), if live == 0 => match caught {
                Ok(tunnel) => Tunnel::Caught(tunnel),
                Err(_) => break,
            },
            Some(()) = closings.recv() => {
                counters.live.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            () = sleep_until_some(expires) => {
                if !portal.is_open() {
                    break;
                }
                // Renewal begins a new publication, on its own axis.
                let renewed = shared.pitcher.publish(advertise.clone()).ok();
                *shared.publication.lock().expect("publication lock") = renewed;
                continue;
            }
            _ = closing.changed() => continue,
        };
        counters.tunnels.fetch_add(1, Ordering::Relaxed);
        counters.live.fetch_add(1, Ordering::Relaxed);
        let (sinks, inbound, closed) = (sinks.clone(), inbound.clone(), closed.clone());
        let id = next_id;
        next_id += 1;
        tunnels.spawn(async move {
            carry(id, tunnel, &sinks, &inbound).await;
            let _ = closed.send(());
        });
    }

    shared.stop_finding();
    drop((sinks, inbound));
    if *closing.borrow() != Closing::Abort {
        let finished = async { while tunnels.join_next().await.is_some() {} };
        let aborted = closing.wait_for(|closing| *closing == Closing::Abort);
        tokio::select! {
            () = finished => {}
            _ = aborted => {}
            () = tokio::time::sleep(linger) => {}
        }
    }
    // Dropping the tunnels closes them; dropping the last of `shared` closes the pitcher.
    tunnels.abort_all();
    while tunnels.join_next().await.is_some() {}
    shared.closed.send_replace(true);
}

async fn catch(catcher: Option<Arc<Catcher>>) -> Result<CatcherTunnel, Error> {
    match catcher {
        Some(catcher) => catcher.catch().await,
        None => std::future::pending().await,
    }
}

async fn sleep_until_some(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Reads one tunnel's frames into the pipe, after handing its sending half to `send`.
async fn read_frames<S: h3::quic::RecvStream>(
    id: u64,
    mut receive: ReceiveHalf<S>,
    inbound: &mpsc::Sender<Inbound>,
    read_end: Option<&watch::Sender<bool>>,
) -> bool {
    let mut frames = Frames::default();
    let finished = loop {
        match receive.recv_data().await {
            Ok(Some(chunk)) => match frames.push(chunk) {
                Some(complete) => {
                    for frame in complete {
                        match frame {
                            Frame::Data(bytes) => {
                                let _ = inbound.send(Inbound::Data(bytes)).await;
                            }
                            Frame::End => {
                                let _ = inbound.send(Inbound::Ended(id)).await;
                                if let Some(read_end) = read_end {
                                    read_end.send_replace(true);
                                }
                            }
                        }
                    }
                }
                None => break false,
            },
            Ok(None) => break true,
            Err(_) => break false,
        }
    };
    if !frames.ended {
        let _ = inbound.send(Inbound::Failed(id)).await;
    }
    // Ended or failed, this side's end need not wait for the peer's any longer.
    if let Some(read_end) = read_end {
        read_end.send_replace(true);
    }
    finished && frames.ended && frames.buffer.is_empty()
}

/// A tunnel's receiving half, as either role holds it.
enum ReceiveHalf<S: h3::quic::RecvStream> {
    Caught(h3::client::RequestStream<S, Bytes>),
    Pitched(h3::server::RequestStream<S, Bytes>),
}

impl<S: h3::quic::RecvStream> ReceiveHalf<S> {
    async fn recv_data(&mut self) -> Result<Option<impl Buf>, h3::error::StreamError> {
        match self {
            Self::Caught(stream) => stream
                .recv_data()
                .await
                .map(|chunk| chunk.map(Either::Left)),
            Self::Pitched(stream) => stream
                .recv_data()
                .await
                .map(|chunk| chunk.map(Either::Right)),
        }
    }
}

/// One of two buffers, as one.
enum Either<L, R> {
    Left(L),
    Right(R),
}

impl<L: Buf, R: Buf> Buf for Either<L, R> {
    fn remaining(&self) -> usize {
        match self {
            Self::Left(buffer) => buffer.remaining(),
            Self::Right(buffer) => buffer.remaining(),
        }
    }

    fn chunk(&self) -> &[u8] {
        match self {
            Self::Left(buffer) => buffer.chunk(),
            Self::Right(buffer) => buffer.chunk(),
        }
    }

    fn advance(&mut self, count: usize) {
        match self {
            Self::Left(buffer) => buffer.advance(count),
            Self::Right(buffer) => buffer.advance(count),
        }
    }
}

/// Sets up the pipe on one tunnel and reads the peer's bytes from it until it ends.
async fn carry(
    id: u64,
    tunnel: Tunnel,
    sinks: &mpsc::UnboundedSender<Sink>,
    inbound: &mpsc::Sender<Inbound>,
) {
    match tunnel {
        Tunnel::Caught(tunnel) => {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("https://{}/", tunnel.remote_address()))
                .body(())
                .expect("a request to the pitcher's address");
            // Opened before the request leaves, so nothing the pitcher sends after it can
            // overtake it.
            let _ = inbound.send(Inbound::Opened(id)).await;
            let mut sender = tunnel.sender();
            let Ok(stream) = sender.send_request(request).await else {
                let _ = inbound.send(Inbound::Failed(id)).await;
                return;
            };
            let (send, mut receive) = stream.split();
            // The pitcher's answer shows it completed the handshake and holds the tunnel too:
            // only then is the tunnel written to.
            match receive.recv_response().await {
                Ok(response) if response.status() == StatusCode::OK => {}
                _ => {
                    let _ = inbound.send(Inbound::Failed(id)).await;
                    return;
                }
            }
            let _ = sinks.send(Sink::Caught(send));
            // The pitcher ends its body only after reading this side's end: every byte has
            // arrived both ways, so the tunnel can close.
            if read_frames(id, ReceiveHalf::Caught(receive), inbound, None).await {
                tunnel.close();
            }
            tunnel.quic().closed().await;
        }
        Tunnel::Pitched(mut tunnel) => {
            let Ok(Some((_, stream))) = tunnel.next_request().await else {
                return;
            };
            let (mut send, receive) = stream.split();
            // Opened before the answer leaves, so nothing the catcher sends after it can
            // overtake it.
            let _ = inbound.send(Inbound::Opened(id)).await;
            let accepted = Response::builder()
                .status(StatusCode::OK)
                .body(())
                .expect("a status alone makes a response");
            if send.send_response(accepted).await.is_err() {
                let _ = inbound.send(Inbound::Failed(id)).await;
                return;
            }
            let (read_end, catcher_ended) = watch::channel(false);
            let _ = sinks.send(Sink::Pitched(send, catcher_ended));
            let reading = read_frames(id, ReceiveHalf::Pitched(receive), inbound, Some(&read_end));
            // The catcher closes the tunnel; until then h3 is driven, and a second request on
            // one tunnel is refused.
            let serving = async { while let Ok(Some(_)) = tunnel.next_request().await {} };
            let (_, ()) = tokio::join!(reading, serving);
            tunnel.quic().closed().await;
        }
    }
}

/// Writes the local side's bytes to one tunnel at a time, moving to the next when a tunnel
/// fails, and ends every tunnel's pipe once the local side ends.
async fn send(
    mut local: tokio::io::ReadHalf<DuplexStream>,
    mut sinks: mpsc::UnboundedReceiver<Sink>,
    closing: watch::Receiver<Closing>,
) {
    let mut open: Vec<Sink> = Vec::new();
    let mut buffer = vec![0; FRAME_BYTES];
    loop {
        let read = tokio::select! {
            sink = sinks.recv() => {
                match sink {
                    Some(sink) => open.push(sink),
                    None => return,
                }
                continue;
            }
            read = local.read(&mut buffer) => read,
        };
        let length = match read {
            Ok(0) | Err(_) => break,
            Ok(length) => length,
        };
        let frame = frame(&buffer[..length]);
        loop {
            if open.is_empty() {
                match sinks.recv().await {
                    Some(sink) => open.push(sink),
                    None => return,
                }
            }
            if open[0].send(frame.clone()).await {
                break;
            }
            open.remove(0);
        }
    }
    // An abandoned pipe is not ended: its tunnels just close.
    if *closing.borrow() == Closing::Abort {
        return;
    }
    // The local side ended: so does every tunnel's pipe, now and as tunnels arrive. A pitcher's
    // half waits on its catcher, so each ends on its own.
    for sink in open {
        tokio::spawn(sink.end());
    }
    while let Some(sink) = sinks.recv().await {
        tokio::spawn(sink.end());
    }
}

/// Delivers every tunnel's bytes to the local side, and ends it once the peer has ended and no
/// tunnel that could still carry its bytes is open.
async fn receive(
    mut local: tokio::io::WriteHalf<DuplexStream>,
    mut inbound: mpsc::Receiver<Inbound>,
) {
    let mut open = HashSet::new();
    let mut ended = false;
    while let Some(event) = inbound.recv().await {
        match event {
            Inbound::Opened(id) => {
                open.insert(id);
            }
            Inbound::Data(chunk) => {
                if local.write_all(&chunk).await.is_err() {
                    return;
                }
            }
            Inbound::Ended(id) => {
                open.remove(&id);
                ended = true;
            }
            Inbound::Failed(id) => {
                open.remove(&id);
            }
        }
        if ended && open.is_empty() {
            let _ = local.shutdown().await;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_across_chunks_and_end_once() {
        let mut body = BytesMut::new();
        body.put(frame(b"hello"));
        body.put(frame(&[7; FRAME_BYTES]));
        body.put_slice(&END);
        let body = body.freeze();

        let mut frames = Frames::default();
        let mut data = Vec::new();
        let mut ends = 0;
        for chunk in body.chunks(3) {
            for frame in frames.push(chunk).unwrap() {
                match frame {
                    Frame::Data(bytes) => data.extend_from_slice(&bytes),
                    Frame::End => ends += 1,
                }
            }
        }
        assert_eq!(ends, 1);
        assert_eq!(data.len(), 5 + FRAME_BYTES);
        assert!(frames.buffer.is_empty());

        assert!(
            frames.push(&b"more"[..]).is_none(),
            "nothing follows the end"
        );
        let mut oversized = Frames::default();
        let length = (FRAME_BYTES as u32 + 1).to_be_bytes();
        assert!(oversized.push(&length[..]).is_none());
    }
}
