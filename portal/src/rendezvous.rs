use std::net::SocketAddr;

use crate::trust::{
    RendezvousBootstrap as TrustRendezvousBootstrap,
    RendezvousBootstrapError as TrustRendezvousBootstrapError,
    RENDEZVOUS_MAGIC as TRUST_RENDEZVOUS_MAGIC,
};
use crate::{DropspotEndpoint, DropspotPacket};

#[derive(Clone, PartialEq, Eq)]
pub struct RendezvousContext {
    bootstrap: TrustRendezvousBootstrap,
}

impl std::fmt::Debug for RendezvousContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RendezvousContext(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendezvousError {
    InvalidAddress,
    InvalidBootstrap,
    EntropyUnavailable,
}

impl std::fmt::Display for RendezvousError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidAddress => "rendezvous address is invalid",
            Self::InvalidBootstrap => "rendezvous bootstrap is invalid",
            Self::EntropyUnavailable => "rendezvous session entropy is unavailable",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for RendezvousError {}

impl From<TrustRendezvousBootstrapError> for RendezvousError {
    fn from(_: TrustRendezvousBootstrapError) -> Self {
        Self::InvalidBootstrap
    }
}

impl RendezvousContext {
    pub fn new(
        address: impl ToString,
        server_name: impl Into<String>,
    ) -> Result<Self, RendezvousError> {
        let mut session_nonce = [0u8; 32];
        getrandom::fill(&mut session_nonce).map_err(|_| RendezvousError::EntropyUnavailable)?;
        Self::new_with_nonce(address, server_name, session_nonce)
    }

    pub fn new_with_nonce(
        address: impl ToString,
        server_name: impl Into<String>,
        session_nonce: impl AsRef<[u8]>,
    ) -> Result<Self, RendezvousError> {
        let address = address
            .to_string()
            .parse::<SocketAddr>()
            .map_err(|_| RendezvousError::InvalidAddress)?;
        let bootstrap = TrustRendezvousBootstrap::new(address, server_name.into(), session_nonce)?;
        Ok(Self { bootstrap })
    }

    pub fn address(&self) -> SocketAddr {
        self.bootstrap.address()
    }

    pub fn server_name(&self) -> &str {
        self.bootstrap.server_name().as_str()
    }

    pub fn session_nonce(&self) -> &[u8] {
        self.bootstrap.session_nonce()
    }

    pub(crate) fn bootstrap(&self) -> &TrustRendezvousBootstrap {
        &self.bootstrap
    }

    pub fn encode_dropspot_payload(&self) -> Vec<u8> {
        self.bootstrap
            .encode()
            .expect("validated rendezvous bootstrap encodes")
    }

    pub fn decode_dropspot_payload(payload: &[u8]) -> Result<Self, ProtocolError> {
        if payload.len() < TRUST_RENDEZVOUS_MAGIC.len() || &payload[..4] != TRUST_RENDEZVOUS_MAGIC {
            return Err(ProtocolError::UnsupportedVersion);
        }
        let bootstrap = TrustRendezvousBootstrap::decode(payload).map_err(|error| match error {
            TrustRendezvousBootstrapError::WrongMagic => ProtocolError::UnsupportedVersion,
            TrustRendezvousBootstrapError::Encoding(_)
            | TrustRendezvousBootstrapError::Name(_)
            | TrustRendezvousBootstrapError::InvalidAddressFamily(_)
            | TrustRendezvousBootstrapError::InvalidPort
            | TrustRendezvousBootstrapError::Ipv4MappedIpv6
            | TrustRendezvousBootstrapError::NonZeroIpv6Scope
            | TrustRendezvousBootstrapError::InvalidSessionNonce { .. } => {
                ProtocolError::InvalidMessage
            }
        })?;
        Ok(Self { bootstrap })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    UnsupportedVersion,
    InvalidMessage,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProtocolPayload(Vec<u8>);

impl std::fmt::Debug for ProtocolPayload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProtocolPayload")
            .field("len", &self.0.len())
            .finish()
    }
}

impl ProtocolPayload {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub trait PacketCodec {
    type Error;

    fn encode(
        &self,
        endpoint: DropspotEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<DropspotPacket, Self::Error>;

    fn decode(
        &self,
        endpoint: DropspotEndpoint,
        packet: &DropspotPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendezvous() -> RendezvousContext {
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "localhost", [0x44; 32]).unwrap()
    }

    #[test]
    fn rendezvous_rejects_empty_boundary_values() {
        assert_eq!(
            RendezvousContext::new("", "localhost"),
            Err(RendezvousError::InvalidAddress)
        );
        assert_eq!(
            RendezvousContext::new("127.0.0.1:4545", ""),
            Err(RendezvousError::InvalidBootstrap)
        );
        assert_eq!(
            RendezvousContext::new_with_nonce("127.0.0.1:4545", "localhost", Vec::new()),
            Err(RendezvousError::InvalidBootstrap)
        );
    }

    #[test]
    fn rendezvous_payload_is_prb2_and_rejects_old_wire() {
        let rendezvous = rendezvous();
        let payload = rendezvous.encode_dropspot_payload();
        assert!(payload.starts_with(b"PRB2"));
        assert_eq!(
            RendezvousContext::decode_dropspot_payload(&payload),
            Ok(rendezvous)
        );
        assert_eq!(
            RendezvousContext::decode_dropspot_payload(b"PDP1-old-wire"),
            Err(ProtocolError::UnsupportedVersion)
        );
    }
}
