use std::{fmt, net::SocketAddr, sync::Arc};

use crate::{
    discovery::packet::{self, PacketCandidate},
    ChannelError, ChannelGrant, DiscoveryError, DropspotEndpoint, DropspotPacket, PacketCodec,
    PeerPolicy, PortalTrustProfile, ProtocolPayload, RendezvousContext,
};

#[derive(Clone)]
pub struct PortalChannelCodec {
    profile: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    authorization: Authorization,
    generation: u64,
    round: u64,
}

#[derive(Clone)]
enum Authorization {
    Endpoint,
    Operator(PeerPolicy),
}

impl PortalChannelCodec {
    pub fn for_endpoint(
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
    ) -> Result<Self, DiscoveryError> {
        if profile.identity_certificate_digest() != grant.endpoint_identity_digest()
            || profile
                .channel_grant_by_selector(&grant.selector_for_policy())
                .is_err()
        {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        Ok(Self {
            profile,
            grant,
            authorization: Authorization::Endpoint,
            generation: 0,
            round: 0,
        })
    }

    pub fn for_operator(
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        peer_policy: PeerPolicy,
    ) -> Result<Self, DiscoveryError> {
        if profile.identity_certificate_digest() != grant.operator_identity_digest()
            || peer_policy.endpoint_identity_digest() != grant.endpoint_identity_digest()
            || profile
                .channel_grant_by_selector(&grant.selector_for_policy())
                .is_err()
            || !peer_policy
                .permitted_grants()
                .contains(&grant.selector_for_policy())
        {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        Ok(Self {
            profile,
            grant,
            authorization: Authorization::Operator(peer_policy),
            generation: 0,
            round: 0,
        })
    }

    pub fn seal(
        &self,
        endpoint: DropspotEndpoint,
        generation: u64,
        round: u64,
        rendezvous: &RendezvousContext,
    ) -> Result<DropspotPacket, DiscoveryError> {
        if !matches!(self.authorization, Authorization::Endpoint) {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        Ok(DropspotPacket::new(packet::seal(
            &self.profile,
            &self.grant,
            endpoint,
            generation,
            round,
            rendezvous,
        )?))
    }

    pub fn decode_with_generation(
        &self,
        endpoint: DropspotEndpoint,
        packet: &DropspotPacket,
    ) -> Result<Option<AuthenticatedDiscovery>, DiscoveryError> {
        let Authorization::Operator(peer_policy) = &self.authorization else {
            return Err(DiscoveryError::PeerNotAuthorized);
        };
        let Some(candidate) = packet::open(
            &self.profile,
            &self.grant,
            peer_policy,
            endpoint,
            packet.as_bytes(),
        )?
        else {
            return Ok(None);
        };
        Ok(Some(AuthenticatedDiscovery::from_packet(
            candidate,
            peer_policy.clone(),
        )))
    }

    pub fn max_buffered_candidates(&self) -> u32 {
        self.profile
            .parameters()
            .max_buffered_discovery_candidates()
    }

    fn encode_payload(
        &self,
        endpoint: DropspotEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<DropspotPacket, DiscoveryError> {
        let rendezvous = RendezvousContext::decode_dropspot_payload(payload.as_bytes())
            .map_err(|_| DiscoveryError::InvalidMessage)?;
        self.seal(endpoint, self.generation, self.round, &rendezvous)
    }
}

impl fmt::Debug for PortalChannelCodec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PortalChannelCodec")
            .field("grant", &self.grant)
            .field("generation", &self.generation)
            .field("round", &self.round)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AuthenticatedDiscovery {
    pub generation: u64,
    pub round: u64,
    pub bootstrap: RendezvousContext,
    pub payload: ProtocolPayload,
    pub peer_policy: PeerPolicy,
}

impl fmt::Debug for AuthenticatedDiscovery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthenticatedDiscovery")
            .field("generation", &self.generation)
            .field("round", &self.round)
            .field("bootstrap", &"<redacted>")
            .field("peer_policy", &"<redacted>")
            .finish()
    }
}

impl AuthenticatedDiscovery {
    pub(crate) fn from_rendezvous(
        bootstrap: RendezvousContext,
        generation: u64,
        round: u64,
        peer_policy: PeerPolicy,
    ) -> Self {
        let payload = ProtocolPayload::new(bootstrap.encode_dropspot_payload());
        Self {
            generation,
            round,
            bootstrap,
            payload,
            peer_policy,
        }
    }

    fn from_packet(candidate: PacketCandidate, peer_policy: PeerPolicy) -> Self {
        Self::from_rendezvous(
            candidate.bootstrap,
            candidate.generation,
            candidate.round,
            peer_policy,
        )
    }

    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.bootstrap
    }

    pub fn address(&self) -> SocketAddr {
        self.bootstrap.address()
    }

    pub fn server_name(&self) -> &str {
        self.bootstrap.server_name()
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn round(&self) -> u64 {
        self.round
    }

    pub fn peer_policy(&self) -> &PeerPolicy {
        &self.peer_policy
    }
}

impl PacketCodec for PortalChannelCodec {
    type Error = DiscoveryError;

    fn encode(
        &self,
        endpoint: DropspotEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<DropspotPacket, Self::Error> {
        self.encode_payload(endpoint, payload)
    }

    fn decode(
        &self,
        endpoint: DropspotEndpoint,
        packet: &DropspotPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error> {
        Ok(self
            .decode_with_generation(endpoint, packet)?
            .map(|candidate| candidate.payload))
    }
}

impl From<ChannelError> for DiscoveryError {
    fn from(_: ChannelError) -> Self {
        Self::InvalidConfiguration
    }
}
