// SPDX-License-Identifier: BUSL-1.1
//! What a test of a crate built on Portal needs to run members on a clock the test moves.
//!
//! Portal keeps two kinds of time. The portal's own clock (`Clock`) runs round ticks,
//! publication expiry, window liveness, and catcher staleness; budgets, deadlines, patience, and
//! QUIC's timers run on Tokio's timer. Both read Tokio's clock, so pausing it
//! (`#[tokio::test(start_paused = true)]`) holds every one of them still until the runtime has
//! nothing left to do, when Tokio moves its clock to the next timer.
//!
//! A member on the operating system's network needs real time even then: Tokio does not count
//! a datagram in flight on a real socket as work, so while a member waits on one, a paused
//! clock jumps ahead to the next timer and deadlines pass early. A session over real sockets
//! runs on real time.
//!
//! A `Network` carries datagrams between sockets of one process instead, each taking the
//! network's latency on Tokio's clock to arrive. Members made on it (`Network::member`), and
//! Dropspots served on it, rendezvous and hold sessions with no real socket, and time moves only
//! as the runtime's timers fall due or as a test moves it. `Clock::manual` gives a member a
//! portal clock that moves only when a test advances it.
//!
//! ```
//! # use std::net::SocketAddr;
//! # use portal::{testing::Network, PortalKey, Surface};
//! # fn portals(network: &Network, key: impl Fn() -> PortalKey) -> Result<(), portal::Error> {
//! let surface = || Surface::listen(&[SocketAddr::from(([127, 0, 0, 1], 0))]);
//! let one = network.member(key()).open(surface())?;
//! let other = network.member(key()).open(surface())?;
//! # Ok(())
//! # }
//! ```

use std::{
    collections::{HashMap, VecDeque},
    fmt, io,
    io::IoSliceMut,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    task::{Context, Poll, Waker},
    time::Duration,
};

use quinn::{
    AsyncUdpSocket, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use tokio::time::{Instant, Sleep};

// The roles of a rendezvous, its tunnels, and the Dropspot caller, one step at a time, with the
// crates their types come from, for tests of the steps themselves.
pub use bytes;
pub use h3;
pub use h3_quinn;
pub use http;
pub use quinn;

pub use crate::catcher::{Catcher, CatcherState, CatcherStatus};
pub use crate::dropspot::{DropspotReader, DropspotWriter, RequestError};
pub use crate::member::Member;
pub use crate::pitcher::{
    Pitcher, PitcherState, PitcherStatus, Publication, PublicationState, PublicationStatus,
};
pub use crate::platform::{Clock, ManualTime};
pub use crate::transport::{PinCheck, TunnelKey, dropspot_client};
pub use crate::tunnel::{CatcherTunnel, PitcherTunnel, SendRequest, ServerStream};

use crate::{PortalKey, net::Net};

/// How long a datagram takes to arrive on a `Network::new`.
pub const LATENCY: Duration = Duration::from_millis(1);

/// The most datagrams a socket holds unread; it drops more, as a full receive buffer does.
const INBOX_DATAGRAMS: usize = 4096;

/// The first port a socket bound to port 0 is given.
const EPHEMERAL: u16 = 49_152;

/// A network in memory: one host that holds every address, carrying datagrams between the
/// sockets bound on it after the network's latency on Tokio's clock. A datagram to an address
/// nothing is bound at is dropped. Clones are the same network.
#[derive(Clone)]
pub struct Network(Arc<Fabric>);

struct Fabric {
    latency: Duration,
    bound: Mutex<Bound>,
}

/// The sockets bound on a network, by address; an unspecified address holds its port on every
/// address of its family.
struct Bound {
    sockets: HashMap<SocketAddr, Weak<Inbox>>,
    next_port: u16,
}

impl Network {
    /// A network whose datagrams take `LATENCY` to arrive.
    pub fn new() -> Self {
        Self::with_latency(LATENCY)
    }

    /// A network whose datagrams take `latency` to arrive. A latency above zero lets Tokio's
    /// paused clock move while members exchange datagrams, as it would while they wait on a
    /// real network.
    pub fn with_latency(latency: Duration) -> Self {
        Self(Arc::new(Fabric {
            latency,
            bound: Mutex::new(Bound {
                sockets: HashMap::new(),
                next_port: EPHEMERAL,
            }),
        }))
    }

    /// A member for `key` whose sockets bind on this network, on the monotonic clock.
    pub fn member(&self, key: PortalKey) -> Arc<Member> {
        self.member_with(key, Clock::new())
    }

    /// A member for `key` whose sockets bind on this network, on `clock`, such as one from
    /// `Clock::manual`.
    pub fn member_with(&self, key: PortalKey, clock: Clock) -> Arc<Member> {
        Member::build(key, clock, Net::Memory(self.clone()))
    }

    /// A socket bound at `address`, or at a free port of its address when its port is 0. An
    /// unspecified address binds the port on every address of its family. QUIC takes the socket
    /// with `quinn::Endpoint::new_with_abstract_socket`.
    pub fn bind(&self, address: SocketAddr) -> io::Result<Socket> {
        let mut bound = self.0.bound.lock().expect("network lock");
        bound.sockets.retain(|_, inbox| inbox.strong_count() > 0);
        let address = if address.port() == 0 {
            bound.free_port(address.ip())?
        } else if bound.taken(address) {
            return Err(io::ErrorKind::AddrInUse.into());
        } else {
            address
        };
        let inbox = Arc::new(Inbox::default());
        bound.sockets.insert(address, Arc::downgrade(&inbox));
        Ok(Socket {
            network: self.clone(),
            local: address,
            inbox,
        })
    }

    /// Carries `contents` from `source` to the socket bound at `destination`, if one is.
    fn carry(&self, source: SocketAddr, destination: SocketAddr, contents: &[u8]) {
        let inbox = {
            let bound = self.0.bound.lock().expect("network lock");
            let wildcard = SocketAddr::new(unspecified(destination.ip()), destination.port());
            [destination, wildcard]
                .iter()
                .find_map(|address| bound.sockets.get(address).and_then(Weak::upgrade))
        };
        if let Some(inbox) = inbox {
            inbox.deliver(Datagram {
                at: Instant::now() + self.0.latency,
                bytes: contents.to_vec(),
                source,
                destination: destination.ip(),
            });
        }
    }
}

impl Default for Network {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Network {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Network")
            .field("latency", &self.0.latency)
            .finish_non_exhaustive()
    }
}

impl Bound {
    /// Whether binding `address` would share a port with a bound socket.
    fn taken(&self, address: SocketAddr) -> bool {
        let ip = address.ip();
        self.sockets.keys().any(|bound| {
            bound.port() == address.port()
                && bound.is_ipv4() == address.is_ipv4()
                && (bound.ip() == ip || bound.ip().is_unspecified() || ip.is_unspecified())
        })
    }

    /// `ip` with the next port free on it.
    fn free_port(&mut self, ip: IpAddr) -> io::Result<SocketAddr> {
        for _ in EPHEMERAL..=u16::MAX {
            let port = self.next_port;
            self.next_port = port.checked_add(1).unwrap_or(EPHEMERAL);
            let address = SocketAddr::new(ip, port);
            if !self.taken(address) {
                return Ok(address);
            }
        }
        Err(io::ErrorKind::AddrInUse.into())
    }
}

fn unspecified(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    }
}

/// A datagram on its way, and when it arrives.
struct Datagram {
    at: Instant,
    bytes: Vec<u8>,
    source: SocketAddr,
    destination: IpAddr,
}

/// A socket's datagrams, in the order they arrive.
#[derive(Default)]
struct Inbox(Mutex<Queue>);

#[derive(Default)]
struct Queue {
    datagrams: VecDeque<Datagram>,
    /// The task reading the socket.
    reader: Option<Waker>,
    /// Ends when the first datagram arrives.
    arrival: Option<Pin<Box<Sleep>>>,
}

impl Inbox {
    fn deliver(&self, datagram: Datagram) {
        let mut queue = self.0.lock().expect("inbox lock");
        if queue.datagrams.len() < INBOX_DATAGRAMS {
            queue.datagrams.push_back(datagram);
            if let Some(reader) = queue.reader.take() {
                reader.wake();
            }
        }
    }

    /// Fills `bufs` and `meta` with the datagrams that have arrived, or registers the reader to
    /// be woken once one has.
    fn poll_recv(
        &self,
        context: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut queue = self.0.lock().expect("inbox lock");
        let queue = &mut *queue;
        let mut received = 0;
        let room = bufs.len().min(meta.len());
        while received < room {
            let Some(first) = queue.datagrams.front() else {
                break;
            };
            if first.at > Instant::now() {
                let arrival = queue
                    .arrival
                    .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(first.at)));
                arrival.as_mut().reset(first.at);
                if arrival.as_mut().poll(context).is_pending() {
                    break;
                }
            }
            let datagram = queue.datagrams.pop_front().expect("a first datagram");
            let buffer = &mut bufs[received];
            let length = datagram.bytes.len().min(buffer.len());
            buffer[..length].copy_from_slice(&datagram.bytes[..length]);
            meta[received] = RecvMeta {
                addr: datagram.source,
                len: length,
                stride: length,
                ecn: None,
                dst_ip: Some(datagram.destination),
            };
            received += 1;
        }
        if received > 0 {
            return Poll::Ready(Ok(received));
        }
        queue.reader = Some(context.waker().clone());
        Poll::Pending
    }
}

/// A UDP socket bound on a `Network`.
pub struct Socket {
    network: Network,
    local: SocketAddr,
    inbox: Arc<Inbox>,
}

impl Socket {
    /// The address it is bound at.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Sends one datagram to `destination`, which is dropped if nothing is bound there.
    pub fn send_to(&self, contents: &[u8], destination: SocketAddr) -> io::Result<()> {
        self.send(contents, destination, None)
    }

    /// The next datagram to arrive: how many of its bytes `buffer` holds, and where it came
    /// from.
    pub async fn recv_from(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let mut meta = [RecvMeta::default()];
        std::future::poll_fn(|context| {
            self.inbox
                .poll_recv(context, &mut [IoSliceMut::new(buffer)], &mut meta)
        })
        .await?;
        Ok((meta[0].len, meta[0].addr))
    }

    fn send(
        &self,
        contents: &[u8],
        destination: SocketAddr,
        source: Option<IpAddr>,
    ) -> io::Result<()> {
        if destination.is_ipv4() != self.local.is_ipv4() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the destination is of the other address family",
            ));
        }
        let ip = if self.local.ip().is_unspecified() {
            source.unwrap_or(match self.local.ip() {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            })
        } else if source.is_none_or(|source| source == self.local.ip()) {
            self.local.ip()
        } else {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        };
        let source = SocketAddr::new(ip, self.local.port());
        self.network.carry(source, destination, contents);
        Ok(())
    }
}

impl fmt::Debug for Socket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Socket")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let mut bound = self.network.0.bound.lock().expect("network lock");
        let ours = bound
            .sockets
            .get(&self.local)
            .is_some_and(|inbox| ptr_eq(inbox, &self.inbox));
        if ours {
            bound.sockets.remove(&self.local);
        }
    }
}

fn ptr_eq(weak: &Weak<Inbox>, inbox: &Arc<Inbox>) -> bool {
    std::ptr::eq(weak.as_ptr(), Arc::as_ptr(inbox))
}

/// A socket on a network is always writable.
#[derive(Debug)]
struct Writable;

impl UdpPoller for Writable {
    fn poll_writable(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Writable)
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        let size = transmit
            .segment_size
            .unwrap_or(transmit.contents.len())
            .max(1);
        for datagram in transmit.contents.chunks(size) {
            self.send(datagram, transmit.destination, transmit.src_ip)?;
        }
        Ok(())
    }

    fn poll_recv(
        &self,
        context: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.inbox.poll_recv(context, bufs, meta)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }

    fn may_fragment(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(last: u8, port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, last], port))
    }

    #[tokio::test(start_paused = true)]
    async fn a_datagram_arrives_after_the_latency_from_the_address_it_left() {
        let network = Network::with_latency(Duration::from_millis(5));
        let server = network.bind(at(2, 4433)).unwrap();
        let client = network.bind(SocketAddr::from(([0, 0, 0, 0], 0))).unwrap();
        let sent = Instant::now();
        client.send_to(b"ping", server.local_addr()).unwrap();
        let mut buffer = [0; 16];
        let (length, from) = server.recv_from(&mut buffer).await.unwrap();
        assert_eq!(&buffer[..length], b"ping");
        assert_eq!(sent.elapsed(), Duration::from_millis(5));
        // An unspecified address answers from loopback, and the reply reaches it there.
        assert_eq!(from.ip(), IpAddr::from([127, 0, 0, 1]));
        server.send_to(b"pong", from).unwrap();
        let (length, from) = client.recv_from(&mut buffer).await.unwrap();
        assert_eq!((&buffer[..length], from), (&b"pong"[..], at(2, 4433)));
    }

    #[test]
    fn a_port_is_held_until_its_socket_drops() {
        let network = Network::new();
        let held = network.bind(at(2, 4433)).unwrap();
        let in_use = |address| network.bind(address).unwrap_err().kind();
        assert_eq!(in_use(at(2, 4433)), io::ErrorKind::AddrInUse);
        assert_eq!(
            in_use(SocketAddr::from(([0, 0, 0, 0], 4433))),
            io::ErrorKind::AddrInUse
        );
        let other = network.bind(at(3, 4433)).unwrap();
        let (first, second) = (
            network.bind(at(1, 0)).unwrap(),
            network.bind(at(1, 0)).unwrap(),
        );
        assert_ne!(first.local_addr(), second.local_addr());
        drop((held, other));
        network
            .bind(SocketAddr::from(([0, 0, 0, 0], 4433)))
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_datagram_to_an_unbound_address_is_dropped() {
        let network = Network::new();
        let client = network.bind(at(1, 0)).unwrap();
        client.send_to(b"lost", at(9, 9)).unwrap();
        let mut buffer = [0; 4];
        let waited =
            tokio::time::timeout(Duration::from_secs(60), client.recv_from(&mut buffer)).await;
        assert!(waited.is_err());
    }
}
