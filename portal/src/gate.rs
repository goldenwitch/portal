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
use tokio::sync::mpsc::{self, error::TrySendError};

use crate::{pitcher::PitcherState, state::Cell};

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
    /// The pitcher's state, where a datagram dropped from a full queue gets its verdict.
    state: Arc<Cell<PitcherState>>,
}

impl Gate {
    pub fn new(
        inner: Arc<dyn AsyncUdpSocket>,
        admitted: Arc<Admitted>,
        knocks: mpsc::Sender<Datagram>,
        state: Arc<Cell<PitcherState>>,
    ) -> Self {
        Self {
            inner,
            admitted,
            knocks,
            state,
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
                let queued = self.knocks.try_send(Datagram {
                    bytes: datagram.to_vec(),
                    source: meta.addr,
                    destination: meta.dst_ip,
                });
                if let Err(TrySendError::Full(_)) = queued {
                    self.state.update(|state| {
                        state.pitch.datagrams += 1;
                        state.pitch.dropped += 1;
                    });
                }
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

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        net::{Ipv4Addr, SocketAddrV4},
        task::Waker,
    };

    use super::*;

    /// A socket that hands out queued datagrams and records what is sent.
    #[derive(Debug, Default)]
    struct Recording {
        incoming: Mutex<VecDeque<(Vec<u8>, SocketAddr)>>,
        sent: Mutex<Vec<(SocketAddr, Vec<u8>)>>,
    }

    #[derive(Debug)]
    struct Writable;

    impl UdpPoller for Writable {
        fn poll_writable(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncUdpSocket for Recording {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
            Box::pin(Writable)
        }

        fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
            self.sent
                .lock()
                .unwrap()
                .push((transmit.destination, transmit.contents.to_vec()));
            Ok(())
        }

        fn poll_recv(
            &self,
            _: &mut Context,
            bufs: &mut [IoSliceMut<'_>],
            meta: &mut [RecvMeta],
        ) -> Poll<io::Result<usize>> {
            let Some((bytes, addr)) = self.incoming.lock().unwrap().pop_front() else {
                return Poll::Pending;
            };
            bufs[0][..bytes.len()].copy_from_slice(&bytes);
            meta[0] = RecvMeta {
                addr,
                len: bytes.len(),
                stride: bytes.len(),
                ecn: None,
                dst_ip: None,
            };
            Poll::Ready(Ok(1))
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(source(1))
        }
    }

    fn source(port: u16) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
    }

    #[test]
    fn quic_reaches_only_admitted_sources_and_a_full_queue_counts_its_drops() {
        let inner = Arc::new(Recording::default());
        let admitted = Arc::new(Admitted::default());
        admitted.insert(source(7));
        let (knocks, mut queued) = mpsc::channel(1);
        let state = Arc::new(Cell::new(PitcherState::default(), None));
        let gate = Gate::new(inner.clone(), admitted, knocks, state.clone());

        // QUIC sends nothing to a source no knock admitted.
        for port in [8, 7] {
            let transmit = Transmit {
                destination: source(port),
                ecn: None,
                contents: b"quic",
                segment_size: None,
                src_ip: None,
            };
            gate.try_send(&transmit).unwrap();
        }
        assert_eq!(*inner.sent.lock().unwrap(), [(source(7), b"quic".to_vec())]);

        // Unadmitted datagrams go to the knock queue, until it is full; admitted ones to QUIC.
        inner.incoming.lock().unwrap().extend([
            (b"first".to_vec(), source(8)),
            (b"second".to_vec(), source(9)),
            (b"handshake".to_vec(), source(7)),
        ]);
        let mut buffer = [0; 64];
        let mut meta = [RecvMeta::default()];
        let mut context = Context::from_waker(Waker::noop());
        let received = gate.poll_recv(&mut context, &mut [IoSliceMut::new(&mut buffer)], &mut meta);
        assert!(matches!(received, Poll::Ready(Ok(1))));
        assert_eq!(meta[0].addr, source(7));
        assert_eq!(&buffer[..meta[0].len], b"handshake");
        let knock = queued.try_recv().unwrap();
        assert_eq!((knock.bytes, knock.source), (b"first".to_vec(), source(8)));
        assert!(queued.try_recv().is_err());
        let pitch = state.now().pitch;
        assert_eq!((pitch.datagrams, pitch.dropped), (1, 1));

        // Nothing more to read.
        let received = gate.poll_recv(&mut context, &mut [IoSliceMut::new(&mut buffer)], &mut meta);
        assert!(received.is_pending());
    }
}
