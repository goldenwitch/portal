//! The socket under each of a pitcher's addresses. QUIC sees only datagrams from sources a
//! knock admitted and sends only to them; every other datagram is a candidate knock, read
//! silently.

use std::{
    collections::HashSet,
    fmt, io,
    io::IoSliceMut,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, ready},
};

use quinn::{
    AsyncUdpSocket, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use tokio::sync::mpsc;

/// A datagram from a source no knock admitted, and the local address it reached.
pub struct Datagram {
    pub bytes: Vec<u8>,
    pub source: SocketAddr,
    pub destination: Option<IpAddr>,
}

/// How many datagrams from unadmitted sources one poll reads before it yields, so a flood
/// cannot hold QUIC's endpoint driver.
const READS_PER_POLL: usize = 64;

/// The sources an address's knocks admitted.
#[derive(Default)]
pub struct Admitted(Mutex<HashSet<SocketAddr>>);

impl Admitted {
    pub fn insert(&self, source: SocketAddr) -> bool {
        self.0.lock().expect("admission lock").insert(source)
    }

    pub fn remove(&self, source: &SocketAddr) {
        self.0.lock().expect("admission lock").remove(source);
    }

    pub fn contains(&self, source: &SocketAddr) -> bool {
        self.0.lock().expect("admission lock").contains(source)
    }
}

pub struct Gate {
    inner: Arc<dyn AsyncUdpSocket>,
    admitted: Arc<Admitted>,
    knocks: mpsc::Sender<Datagram>,
}

impl Gate {
    pub fn new(
        inner: Arc<dyn AsyncUdpSocket>,
        admitted: Arc<Admitted>,
        knocks: mpsc::Sender<Datagram>,
    ) -> Self {
        Self {
            inner,
            admitted,
            knocks,
        }
    }

    /// Sends one datagram from `source`, the local address a knock reached, waiting for the
    /// socket to take it. Only a socket bound to every address needs the source named; if the
    /// platform will not send from it, the datagram leaves from the default source instead.
    pub async fn send(
        &self,
        source: Option<IpAddr>,
        destination: SocketAddr,
        contents: &[u8],
    ) -> io::Result<()> {
        let wildcard = self
            .inner
            .local_addr()
            .is_ok_and(|local| local.ip().is_unspecified());
        let source = source.filter(|_| wildcard);
        match self.send_from(source, destination, contents).await {
            Err(_) if source.is_some() => self.send_from(None, destination, contents).await,
            result => result,
        }
    }

    async fn send_from(
        &self,
        source: Option<IpAddr>,
        destination: SocketAddr,
        contents: &[u8],
    ) -> io::Result<()> {
        let transmit = Transmit {
            destination,
            ecn: None,
            contents,
            segment_size: None,
            src_ip: source,
        };
        let mut poller = self.inner.clone().create_io_poller();
        loop {
            match self.inner.try_send(&transmit) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::future::poll_fn(|context| poller.as_mut().poll_writable(context)).await?;
                }
                result => return result,
            }
        }
    }
}

impl fmt::Debug for Gate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Gate").finish_non_exhaustive()
    }
}

impl AsyncUdpSocket for Gate {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        // QUIC never sends to a source no knock admitted: the datagram is dropped unsent.
        if self.admitted.contains(&transmit.destination) {
            self.inner.try_send(transmit)
        } else {
            Ok(())
        }
    }

    fn poll_recv(
        &self,
        context: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        for _ in 0..READS_PER_POLL {
            let received = ready!(
                self.inner
                    .poll_recv(context, &mut bufs[..1], &mut meta[..1])
            )?;
            if received == 0 {
                continue;
            }
            let meta = &meta[0];
            if self.admitted.contains(&meta.addr) {
                return Poll::Ready(Ok(1));
            }
            let stride = meta.stride.max(1);
            for datagram in bufs[0][..meta.len].chunks(stride) {
                // A full queue drops the datagram: knocks are read, never waited for.
                let _ = self.knocks.try_send(Datagram {
                    bytes: datagram.to_vec(),
                    source: meta.addr,
                    destination: meta.dst_ip,
                });
            }
        }
        context.waker().wake_by_ref();
        Poll::Pending
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}
