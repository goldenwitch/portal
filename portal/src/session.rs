use std::{error::Error, fmt};

use futures::future::BoxFuture;
use http::Request;
use quinn::Connection;

use crate::{
    ClientRequestStream, PortalChannel, PortalClientSession, PortalServerRequest,
    PortalServerSession, RendezvousContext, WakeTimeAgreement,
};

pub trait PeerDiscovery: Send {
    type Error: Error + Send + Sync + 'static;

    fn announce<'a>(
        &'a mut self,
        channel: &'a PortalChannel,
        rendezvous: &'a RendezvousContext,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;

    fn discover<'a>(
        &'a mut self,
        channel: &'a PortalChannel,
    ) -> BoxFuture<'a, Result<RendezvousContext, Self::Error>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalSessionRole {
    Client,
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalSessionState {
    Ready,
    Announced,
    Discovered,
    Connected(PortalSessionRole),
    Closed,
}

#[derive(Debug)]
pub enum PortalSessionError<E> {
    InvalidState {
        operation: &'static str,
        state: PortalSessionState,
    },
    MissingLocalRendezvous,
    MissingPeerRendezvous,
    Discovery(E),
    Tunnel(Box<dyn Error + Send + Sync>),
}

impl<E: Error> fmt::Display for PortalSessionError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidState { operation, state } => {
                write!(
                    formatter,
                    "cannot {operation} while portal session is {state:?}"
                )
            }
            Self::MissingLocalRendezvous => {
                formatter.write_str("portal session has no announced local rendezvous")
            }
            Self::MissingPeerRendezvous => {
                formatter.write_str("portal session has not discovered a peer")
            }
            Self::Discovery(error) => write!(formatter, "peer discovery failed: {error}"),
            Self::Tunnel(error) => write!(formatter, "portal tunnel failed: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for PortalSessionError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Discovery(error) => Some(error),
            Self::Tunnel(error) => Some(error.as_ref()),
            Self::InvalidState { .. }
            | Self::MissingLocalRendezvous
            | Self::MissingPeerRendezvous => None,
        }
    }
}

enum ActiveTunnel {
    Client(Box<PortalClientSession>),
    Server(Box<PortalServerSession>),
}

pub struct PortalSession<D> {
    discovery: D,
    channel: PortalChannel,
    state: PortalSessionState,
    local_rendezvous: Option<RendezvousContext>,
    peer_rendezvous: Option<RendezvousContext>,
    tunnel: Option<ActiveTunnel>,
}

impl<D: PeerDiscovery> PortalSession<D> {
    pub fn new(discovery: D, channel: PortalChannel) -> Self {
        Self {
            discovery,
            channel,
            state: PortalSessionState::Ready,
            local_rendezvous: None,
            peer_rendezvous: None,
            tunnel: None,
        }
    }

    pub fn channel(&self) -> &PortalChannel {
        &self.channel
    }

    pub const fn state(&self) -> PortalSessionState {
        self.state
    }

    pub fn local_rendezvous(&self) -> Option<&RendezvousContext> {
        self.local_rendezvous.as_ref()
    }

    pub fn peer_rendezvous(&self) -> Option<&RendezvousContext> {
        self.peer_rendezvous.as_ref()
    }

    pub fn agreement(&self) -> Option<&WakeTimeAgreement> {
        match self.tunnel.as_ref()? {
            ActiveTunnel::Client(tunnel) => Some(tunnel.agreement()),
            ActiveTunnel::Server(tunnel) => Some(tunnel.agreement()),
        }
    }

    pub fn session_nonce(&self) -> Option<&[u8]> {
        match self.tunnel.as_ref()? {
            ActiveTunnel::Client(tunnel) => Some(tunnel.session_nonce()),
            ActiveTunnel::Server(tunnel) => Some(tunnel.session_nonce()),
        }
    }

    pub async fn announce(
        &mut self,
        rendezvous: RendezvousContext,
    ) -> Result<(), PortalSessionError<D::Error>> {
        self.ensure_available("announce")?;
        self.discovery
            .announce(&self.channel, &rendezvous)
            .await
            .map_err(PortalSessionError::Discovery)?;
        self.local_rendezvous = Some(rendezvous);
        if self.state == PortalSessionState::Ready {
            self.state = PortalSessionState::Announced;
        }
        Ok(())
    }

    pub async fn discover(&mut self) -> Result<RendezvousContext, PortalSessionError<D::Error>> {
        self.ensure_available("discover")?;
        let rendezvous = self
            .discovery
            .discover(&self.channel)
            .await
            .map_err(PortalSessionError::Discovery)?;
        self.peer_rendezvous = Some(rendezvous.clone());
        self.state = PortalSessionState::Discovered;
        Ok(rendezvous)
    }

    pub async fn connect(&mut self) -> Result<(), PortalSessionError<D::Error>> {
        self.ensure_available("connect")?;
        let rendezvous = self
            .peer_rendezvous
            .clone()
            .ok_or(PortalSessionError::MissingPeerRendezvous)?;
        let tunnel = PortalClientSession::connect(&rendezvous, self.channel.clone())
            .await
            .map_err(PortalSessionError::Tunnel)?;
        self.tunnel = Some(ActiveTunnel::Client(Box::new(tunnel)));
        self.state = PortalSessionState::Connected(PortalSessionRole::Client);
        Ok(())
    }

    pub async fn accept(
        &mut self,
        connection: Connection,
    ) -> Result<(), PortalSessionError<D::Error>> {
        self.ensure_available("accept")?;
        let rendezvous = self
            .local_rendezvous
            .as_ref()
            .ok_or(PortalSessionError::MissingLocalRendezvous)?;
        let tunnel = PortalServerSession::accept(
            connection,
            self.channel.clone(),
            rendezvous.session_nonce(),
        )
        .await
        .map_err(PortalSessionError::Tunnel)?;
        self.tunnel = Some(ActiveTunnel::Server(Box::new(tunnel)));
        self.state = PortalSessionState::Connected(PortalSessionRole::Server);
        Ok(())
    }

    pub async fn send_request(
        &mut self,
        request: Request<()>,
    ) -> Result<ClientRequestStream, PortalSessionError<D::Error>> {
        let Some(ActiveTunnel::Client(tunnel)) = self.tunnel.as_mut() else {
            return Err(PortalSessionError::InvalidState {
                operation: "send a request",
                state: self.state,
            });
        };
        tunnel
            .send_request(request)
            .await
            .map_err(|error| PortalSessionError::Tunnel(Box::new(error)))
    }

    pub async fn next_request(
        &mut self,
    ) -> Result<Option<PortalServerRequest>, PortalSessionError<D::Error>> {
        let Some(ActiveTunnel::Server(tunnel)) = self.tunnel.as_mut() else {
            return Err(PortalSessionError::InvalidState {
                operation: "receive a request",
                state: self.state,
            });
        };
        tunnel
            .next_request()
            .await
            .map_err(PortalSessionError::Tunnel)
    }

    pub async fn close(&mut self) -> Result<(), PortalSessionError<D::Error>> {
        if self.state == PortalSessionState::Closed {
            return Ok(());
        }
        self.state = PortalSessionState::Closed;
        match self.tunnel.take() {
            Some(ActiveTunnel::Client(tunnel)) => {
                tunnel.finish().await.map_err(PortalSessionError::Tunnel)
            }
            Some(ActiveTunnel::Server(_)) | None => Ok(()),
        }
    }

    fn ensure_available(
        &self,
        operation: &'static str,
    ) -> Result<(), PortalSessionError<D::Error>> {
        match self.state {
            PortalSessionState::Connected(_) | PortalSessionState::Closed => {
                Err(PortalSessionError::InvalidState {
                    operation,
                    state: self.state,
                })
            }
            PortalSessionState::Ready
            | PortalSessionState::Announced
            | PortalSessionState::Discovered => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RendezvousContext;

    struct TestDiscovery {
        peer: RendezvousContext,
        announcements: Vec<RendezvousContext>,
    }

    impl PeerDiscovery for TestDiscovery {
        type Error = std::io::Error;

        fn announce<'a>(
            &'a mut self,
            _channel: &'a PortalChannel,
            rendezvous: &'a RendezvousContext,
        ) -> BoxFuture<'a, Result<(), Self::Error>> {
            Box::pin(async move {
                self.announcements.push(rendezvous.clone());
                Ok(())
            })
        }

        fn discover<'a>(
            &'a mut self,
            _channel: &'a PortalChannel,
        ) -> BoxFuture<'a, Result<RendezvousContext, Self::Error>> {
            Box::pin(async move { Ok(self.peer.clone()) })
        }
    }

    fn rendezvous(address: &str, nonce: u8) -> RendezvousContext {
        RendezvousContext::new_with_nonce(address, "localhost", vec![1, 2, 3], [nonce; 32]).unwrap()
    }

    fn channel() -> PortalChannel {
        PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3).unwrap()
    }

    #[tokio::test]
    async fn session_composes_announce_and_discovery() {
        let local = rendezvous("127.0.0.1:4545", 1);
        let peer = rendezvous("127.0.0.1:4546", 2);
        let mut session = PortalSession::new(
            TestDiscovery {
                peer: peer.clone(),
                announcements: Vec::new(),
            },
            channel(),
        );

        assert_eq!(session.state(), PortalSessionState::Ready);
        session.announce(local.clone()).await.unwrap();
        assert_eq!(session.state(), PortalSessionState::Announced);
        assert_eq!(session.local_rendezvous(), Some(&local));

        assert_eq!(session.discover().await.unwrap(), peer);
        assert_eq!(session.state(), PortalSessionState::Discovered);
        assert!(session.peer_rendezvous().is_some());

        session.close().await.unwrap();
        assert_eq!(session.state(), PortalSessionState::Closed);
        assert!(matches!(
            session.discover().await,
            Err(PortalSessionError::InvalidState { .. })
        ));
    }

    #[tokio::test]
    async fn preconnection_handoffs_remain_independent_and_close_is_idempotent() {
        let local = rendezvous("127.0.0.1:4545", 1);
        let peer = rendezvous("127.0.0.1:4546", 2);
        let mut session = PortalSession::new(
            TestDiscovery {
                peer: peer.clone(),
                announcements: Vec::new(),
            },
            channel(),
        );

        assert_eq!(session.discover().await.unwrap(), peer);
        assert_eq!(session.state(), PortalSessionState::Discovered);
        assert!(session.local_rendezvous().is_none());

        session.announce(local.clone()).await.unwrap();
        assert_eq!(session.state(), PortalSessionState::Discovered);
        assert_eq!(session.local_rendezvous(), Some(&local));
        assert_eq!(session.peer_rendezvous(), Some(&peer));

        session.close().await.unwrap();
        assert_eq!(session.state(), PortalSessionState::Closed);
        session.close().await.unwrap();
    }

    #[tokio::test]
    async fn connect_requires_discovered_peer() {
        let mut session = PortalSession::new(
            TestDiscovery {
                peer: rendezvous("127.0.0.1:4546", 2),
                announcements: Vec::new(),
            },
            channel(),
        );

        assert!(matches!(
            session.connect().await,
            Err(PortalSessionError::MissingPeerRendezvous)
        ));
    }
}
