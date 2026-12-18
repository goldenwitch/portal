// SPDX-License-Identifier: BUSL-1.1
//! Where a member's sockets bind: the operating system's network, or, with the `testing`
//! feature, a test's network in memory.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
};

use quinn::{AsyncUdpSocket, EndpointConfig, Runtime, TokioRuntime};

#[cfg(feature = "testing")]
use crate::testing::{Network, Socket};

/// The network a member's sockets bind on.
#[derive(Debug, Clone)]
pub(crate) enum Net {
    /// The operating system's.
    Os,
    /// A test's, in memory.
    #[cfg(feature = "testing")]
    Memory(Network),
}

impl Net {
    /// The local address this host sends from toward `destination`, as its routes choose: a
    /// connected UDP socket that sends nothing. A network in memory sends from loopback.
    pub(crate) fn source_toward(&self, destination: SocketAddr) -> io::Result<IpAddr> {
        match self {
            Self::Os => {
                let any = match destination {
                    SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
                    SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
                };
                let socket = std::net::UdpSocket::bind(any)?;
                socket.connect(destination)?;
                Ok(socket.local_addr()?.ip())
            }
            #[cfg(feature = "testing")]
            Self::Memory(_) => Ok(match destination {
                SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            }),
        }
    }

    /// A socket for QUIC bound at `address`.
    pub(crate) fn bind(&self, address: SocketAddr) -> io::Result<Arc<dyn AsyncUdpSocket>> {
        match self {
            Self::Os => TokioRuntime.wrap_udp_socket(std::net::UdpSocket::bind(address)?),
            #[cfg(feature = "testing")]
            Self::Memory(network) => Ok(Arc::new(network.bind(address)?)),
        }
    }

    /// A client endpoint on a fresh socket bound at `address`.
    pub(crate) fn client(&self, address: SocketAddr) -> io::Result<quinn::Endpoint> {
        match self {
            Self::Os => quinn::Endpoint::client(address),
            #[cfg(feature = "testing")]
            Self::Memory(network) => endpoint(Arc::new(network.bind(address)?)),
        }
    }

    /// A socket a knock is sent and its reply read from, before QUIC takes it over.
    pub(crate) async fn knocker(&self, address: SocketAddr) -> io::Result<Knocker> {
        match self {
            Self::Os => Ok(Knocker::Os(tokio::net::UdpSocket::bind(address).await?)),
            #[cfg(feature = "testing")]
            Self::Memory(network) => Ok(Knocker::Memory(network.bind(address)?)),
        }
    }
}

/// A client endpoint over `socket`, as `quinn::Endpoint::client` makes one.
#[cfg(feature = "testing")]
fn endpoint(socket: Arc<dyn AsyncUdpSocket>) -> io::Result<quinn::Endpoint> {
    quinn::Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        socket,
        Arc::new(TokioRuntime),
    )
}

/// Step 10's socket: a knock leaves from it, its reply arrives at it, and Step 11's dial goes
/// on from it.
pub(crate) enum Knocker {
    Os(tokio::net::UdpSocket),
    #[cfg(feature = "testing")]
    Memory(Socket),
}

impl Knocker {
    pub(crate) async fn send_to(&self, contents: &[u8], to: SocketAddr) -> io::Result<()> {
        match self {
            Self::Os(socket) => socket.send_to(contents, to).await.map(drop),
            #[cfg(feature = "testing")]
            Self::Memory(socket) => socket.send_to(contents, to),
        }
    }

    pub(crate) async fn recv_from(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        match self {
            Self::Os(socket) => socket.recv_from(buffer).await,
            #[cfg(feature = "testing")]
            Self::Memory(socket) => socket.recv_from(buffer).await,
        }
    }

    /// A client endpoint on this socket.
    pub(crate) fn into_endpoint(self) -> io::Result<quinn::Endpoint> {
        match self {
            Self::Os(socket) => quinn::Endpoint::new(
                EndpointConfig::default(),
                None,
                socket.into_std()?,
                Arc::new(TokioRuntime),
            ),
            #[cfg(feature = "testing")]
            Self::Memory(socket) => endpoint(Arc::new(socket)),
        }
    }
}
