use std::{error::Error, fmt, sync::Arc};

use futures::future::BoxFuture;
use http::Request;

use crate::{
    ActionValidity, ChannelGrant, ClientRequestStream, DiscoveredRendezvous, GrantSelector,
    IncomingPortalConnection, PortalChannel, PortalClientSession, PortalServerRequest,
    PortalServerSession, PortalTrustProfile, PublicationRegistry, RendezvousContext,
    TrustLookupError, WakeTimeAgreement,
};

pub trait PeerDiscovery: Send {
    type Error: Error + Send + Sync + 'static;

    fn announce<'a>(
        &'a mut self,
        profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
        rendezvous: &'a RendezvousContext,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;

    fn discover<'a>(
        &'a mut self,
        profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
    ) -> BoxFuture<'a, Result<DiscoveredRendezvous, Self::Error>>;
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
    InvalidGrant,
    Trust(TrustLookupError),
    Discovery(E),
    DiscoveryProtocol(crate::DiscoveryError),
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
            Self::InvalidGrant => formatter.write_str("portal session channel grant is invalid"),
            Self::Trust(error) => write!(formatter, "portal trust lookup failed: {error}"),
            Self::Discovery(error) => write!(formatter, "peer discovery failed: {error}"),
            Self::DiscoveryProtocol(error) => {
                write!(formatter, "discovery protocol failed: {error}")
            }
            Self::Tunnel(error) => write!(formatter, "portal tunnel failed: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for PortalSessionError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Discovery(error) => Some(error),
            Self::DiscoveryProtocol(error) => Some(error),
            Self::Tunnel(error) => Some(error.as_ref()),
            Self::InvalidState { .. }
            | Self::MissingLocalRendezvous
            | Self::MissingPeerRendezvous
            | Self::InvalidGrant => None,
            Self::Trust(error) => Some(error),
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
    profile: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    state: PortalSessionState,
    publications: PublicationRegistry,
    local_rendezvous: Option<RendezvousContext>,
    peer_rendezvous: Option<RendezvousContext>,
    peer_policy: Option<crate::PeerPolicy>,
    tunnel: Option<ActiveTunnel>,
}

impl<D: PeerDiscovery> PortalSession<D> {
    pub fn new(
        discovery: D,
        channel: PortalChannel,
        profile: Arc<PortalTrustProfile>,
        grant: GrantSelector,
    ) -> Result<Self, PortalSessionError<D::Error>> {
        let grant = profile
            .channel_grant_by_selector(&grant)
            .map_err(PortalSessionError::Trust)?
            .clone();
        if channel.id() != grant.channel_id()
            || channel.domain() != grant.domain()
            || channel.key_bytes() != grant.secret_bytes()
            || channel.required_rounds() != usize::from(grant.quorum_width())
        {
            return Err(PortalSessionError::InvalidGrant);
        }
        Ok(Self {
            discovery,
            channel,
            profile: profile.clone(),
            grant,
            state: PortalSessionState::Ready,
            publications: PublicationRegistry::new(profile.clone()),
            local_rendezvous: None,
            peer_rendezvous: None,
            peer_policy: None,
            tunnel: None,
        })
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
        self.publications
            .register(rendezvous.clone(), self.grant.clone())
            .map_err(PortalSessionError::DiscoveryProtocol)?;
        self.discovery
            .announce(
                self.profile.clone(),
                &self.grant,
                &self.channel,
                &rendezvous,
            )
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
        let handoff = self
            .discovery
            .discover(self.profile.clone(), &self.grant, &self.channel)
            .await
            .map_err(PortalSessionError::Discovery)?;
        let rendezvous = handoff.rendezvous().clone();
        self.peer_rendezvous = Some(rendezvous.clone());
        self.peer_policy = Some(handoff.peer_policy().clone());
        self.state = PortalSessionState::Discovered;
        Ok(rendezvous)
    }

    pub async fn connect(&mut self) -> Result<(), PortalSessionError<D::Error>> {
        self.ensure_available("connect")?;
        let rendezvous = self
            .peer_rendezvous
            .clone()
            .ok_or(PortalSessionError::MissingPeerRendezvous)?;
        let peer_policy = self
            .peer_policy
            .as_ref()
            .ok_or(PortalSessionError::MissingPeerRendezvous)?;
        let expected_policy = self
            .profile
            .peer_policy(rendezvous.server_name())
            .map_err(PortalSessionError::Trust)?;
        if expected_policy != peer_policy
            || expected_policy.endpoint_identity_digest() != self.grant.endpoint_identity_digest()
        {
            return Err(PortalSessionError::InvalidGrant);
        }
        let tunnel = PortalClientSession::connect(
            &rendezvous,
            self.channel.clone(),
            self.profile.clone(),
            self.grant.clone(),
        )
        .await
        .map_err(PortalSessionError::Tunnel)?;
        self.tunnel = Some(ActiveTunnel::Client(Box::new(tunnel)));
        self.state = PortalSessionState::Connected(PortalSessionRole::Client);
        Ok(())
    }

    pub async fn accept(
        &mut self,
        incoming: IncomingPortalConnection,
    ) -> Result<(), PortalSessionError<D::Error>> {
        self.ensure_available("accept")?;
        if !Arc::ptr_eq(&incoming.profile, &self.profile) {
            return Err(PortalSessionError::InvalidGrant);
        }
        let _rendezvous = self
            .local_rendezvous
            .as_ref()
            .ok_or(PortalSessionError::MissingLocalRendezvous)?;
        let tunnel =
            PortalServerSession::accept(incoming, self.channel.clone(), self.publications.clone())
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
            .map_err(PortalSessionError::Tunnel)
    }

    pub fn action_proof_hex(
        &self,
        action: &ActionValidity,
    ) -> Result<String, PortalSessionError<D::Error>> {
        let Some(ActiveTunnel::Client(tunnel)) = self.tunnel.as_ref() else {
            return Err(PortalSessionError::InvalidState {
                operation: "create an action proof",
                state: self.state,
            });
        };
        tunnel
            .action_proof_hex(action)
            .map_err(PortalSessionError::Tunnel)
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
        self.publications.retire_all();
        match self.tunnel.take() {
            Some(ActiveTunnel::Client(tunnel)) => {
                tunnel.finish().await.map_err(PortalSessionError::Tunnel)
            }
            Some(ActiveTunnel::Server(tunnel)) => {
                tunnel.finish().await.map_err(PortalSessionError::Tunnel)
            }
            None => Ok(()),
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

impl<D> Drop for PortalSession<D> {
    fn drop(&mut self) {
        self.publications.retire_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        trust::{
            mint::{mint_portal, mint_root},
            DiscoveryDecryptionKey, DiscoverySigningKey, OperatorPolicy, PeerPolicy, SystemClock,
        },
        RendezvousContext,
    };

    struct TestDiscovery {
        peer: RendezvousContext,
        announcements: Vec<RendezvousContext>,
    }

    impl PeerDiscovery for TestDiscovery {
        type Error = std::io::Error;

        fn announce<'a>(
            &'a mut self,
            _profile: Arc<PortalTrustProfile>,
            _grant: &'a ChannelGrant,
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
            profile: Arc<PortalTrustProfile>,
            _grant: &'a ChannelGrant,
            _channel: &'a PortalChannel,
        ) -> BoxFuture<'a, Result<DiscoveredRendezvous, Self::Error>> {
            Box::pin(async move {
                let policy = profile
                    .peer_policy(self.peer.server_name())
                    .map_err(|error| std::io::Error::other(error.to_string()))?
                    .clone();
                Ok(DiscoveredRendezvous::new(self.peer.clone(), 1, 0, policy))
            })
        }
    }

    fn rendezvous(address: &str, nonce: u8) -> RendezvousContext {
        RendezvousContext::new_with_nonce(address, "localhost", [nonce; 32]).unwrap()
    }

    fn channel() -> PortalChannel {
        PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3).unwrap()
    }

    fn profile() -> (Arc<PortalTrustProfile>, GrantSelector) {
        let root = mint_root().unwrap();
        let portal = mint_portal(&root).unwrap();
        let operator_digest = [0x22; 32];
        let operator_decryption = DiscoveryDecryptionKey::from_bytes([0x24; 32]);
        let operator_signing = DiscoverySigningKey::from_bytes([0x25; 32]);
        let peer_decryption = DiscoveryDecryptionKey::from_bytes([0x26; 32]);
        let peer_signing = DiscoverySigningKey::from_bytes([0x27; 32]);
        let grant = ChannelGrant::new(
            "target-a",
            "portal.wake.v1",
            [0x11; 32],
            3,
            operator_digest,
            portal.identity_certificate_digest(),
        )
        .unwrap();
        let selector = grant.selector_for_policy();
        let peer = PeerPolicy::new(
            "localhost",
            portal.identity_certificate_digest(),
            peer_decryption.public_key(),
            peer_signing.verifying_key().to_bytes(),
            vec![selector.clone()],
        )
        .unwrap();
        let operator = OperatorPolicy::new(
            operator_digest,
            "operator.test",
            operator_decryption.public_key(),
            operator_signing.verifying_key().to_bytes(),
            vec![selector.clone()],
        )
        .unwrap();
        let profile = portal
            .profile_builder("local.test")
            .unwrap()
            .clock(Arc::new(SystemClock))
            .peer_policy(peer)
            .operator_policy(operator)
            .channel_grant(grant)
            .build()
            .unwrap();
        (profile, selector)
    }

    #[tokio::test]
    async fn session_composes_announce_and_discovery() {
        let local = rendezvous("127.0.0.1:4545", 1);
        let peer = rendezvous("127.0.0.1:4546", 2);
        let (profile, selector) = profile();
        let mut session = PortalSession::new(
            TestDiscovery {
                peer: peer.clone(),
                announcements: Vec::new(),
            },
            channel(),
            profile,
            selector,
        )
        .unwrap();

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

    #[test]
    fn session_rejects_a_channel_width_that_differs_from_the_grant() {
        let (profile, selector) = profile();
        let result = PortalSession::new(
            TestDiscovery {
                peer: rendezvous("127.0.0.1:4546", 2),
                announcements: Vec::new(),
            },
            PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 2).unwrap(),
            profile,
            selector,
        );

        assert!(matches!(result, Err(PortalSessionError::InvalidGrant)));
    }

    #[tokio::test]
    async fn preconnection_handoffs_remain_independent_and_close_is_idempotent() {
        let local = rendezvous("127.0.0.1:4545", 1);
        let peer = rendezvous("127.0.0.1:4546", 2);
        let (profile, selector) = profile();
        let mut session = PortalSession::new(
            TestDiscovery {
                peer: peer.clone(),
                announcements: Vec::new(),
            },
            channel(),
            profile,
            selector,
        )
        .unwrap();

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
        let (profile, selector) = profile();
        let mut session = PortalSession::new(
            TestDiscovery {
                peer: rendezvous("127.0.0.1:4546", 2),
                announcements: Vec::new(),
            },
            channel(),
            profile,
            selector,
        )
        .unwrap();

        assert!(matches!(
            session.connect().await,
            Err(PortalSessionError::MissingPeerRendezvous)
        ));
    }
}
