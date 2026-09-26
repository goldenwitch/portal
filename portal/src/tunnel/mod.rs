mod binding;
mod client;
mod credentials;
mod headers;
mod listener;
mod rustls_verifiers;
mod server;
#[cfg(test)]
mod test_support;
mod verify;

use std::{error::Error, fmt};

use bytes::{Buf, Bytes};
use h3::error::{ConnectionError, StreamError};
use h3_quinn::BidiStream;
use tokio::task::JoinHandle;

use crate::trust::PortalTrustProfile;

pub use client::{client_config, PortalClientSession};
pub use headers::{
    ACTION_EXPIRES_HEADER, ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
    BOOTSTRAP_DIGEST_HEADER, DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS, SESSION_NONCE_HEADER,
    SESSION_PROOF_HEADER, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER, TIME_LIFETIME_HEADER, TIME_OPERATOR_RECEIVED_HEADER,
    TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};
pub use listener::{IncomingPortalConnection, PortalListener};
pub use server::{PortalServerRequest, PortalServerSession};

pub type ServerRequestStream = h3::server::RequestStream<BidiStream<Bytes>, Bytes>;
pub type ClientRequestStream = h3::client::RequestStream<BidiStream<Bytes>, Bytes>;
pub type TunnelError = Box<dyn Error + Send + Sync>;

pub(super) fn trusted_millis(profile: &PortalTrustProfile) -> Result<i64, TunnelError> {
    profile
        .trusted_time()
        .map_err(|_| TunnelFailure::ClockUnavailable)?
        .checked_mul(1_000)
        .ok_or(TunnelFailure::ClockUnavailable.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelFailure {
    InvalidBootstrap,
    InvalidServiceName,
    CredentialInvalid,
    PeerNotAuthorized,
    MissingPeerCertificate,
    ChannelBindingFailed,
    InvalidNegotiation,
    InvalidHeader,
    DuplicateHeader,
    UnexpectedRequest,
    ChannelMismatch,
    PublicationInactive,
    CapacityExceeded,
    ClockUnavailable,
    DeadlineExceeded,
    HandshakeBudgetExceeded,
}

impl fmt::Display for TunnelFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidBootstrap => "rendezvous bootstrap is invalid",
            Self::InvalidServiceName => "tunnel service name is invalid",
            Self::CredentialInvalid => "tunnel credential is invalid",
            Self::PeerNotAuthorized => "tunnel peer is not authorized",
            Self::MissingPeerCertificate => "tunnel peer did not present a certificate chain",
            Self::ChannelBindingFailed => "tunnel channel binding failed",
            Self::InvalidNegotiation => "tunnel opening negotiation failed",
            Self::InvalidHeader => "tunnel header is invalid",
            Self::DuplicateHeader => "tunnel security header occurred more than once",
            Self::UnexpectedRequest => "tunnel request was unexpected",
            Self::ChannelMismatch => "channel grant does not match the selected channel",
            Self::PublicationInactive => "tunnel publication or profile is inactive",
            Self::CapacityExceeded => "tunnel admission capacity exceeded",
            Self::ClockUnavailable => "trusted local clock is unavailable",
            Self::DeadlineExceeded => "tunnel credential or connection deadline expired",
            Self::HandshakeBudgetExceeded => "tunnel handshake budget expired",
        };
        formatter.write_str(message)
    }
}

impl Error for TunnelFailure {}

pub(crate) fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub async fn collect_server_body<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, StreamError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await? {
        body.extend_from_slice(chunk.chunk());
    }
    Ok(body)
}

pub async fn collect_client_body<S>(
    stream: &mut h3::client::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, StreamError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await? {
        body.extend_from_slice(chunk.chunk());
    }
    Ok(body)
}

pub(crate) struct DriverGuard(pub(crate) Option<JoinHandle<Result<(), ConnectionError>>>);

impl Drop for DriverGuard {
    fn drop(&mut self) {
        if let Some(driver) = self.0.take() {
            driver.abort();
        }
    }
}

pub async fn finish_server_stream<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    match stream.finish().await {
        Ok(()) => Ok(()),
        Err(StreamError::RemoteTerminate { code, .. }) if code == h3::error::Code::H3_NO_ERROR => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}
