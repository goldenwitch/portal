use std::{
    collections::HashSet,
    error::Error,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    BoardEndpoint, BoardPacket, BoardProfile, PacketCodec, PortalChannel, ProtocolPayload,
    RendezvousContext, BOARD_ENDPOINT_COUNT,
};
use bytes::{Buf, Bytes};
use h3::error::{ConnectionError, StreamError};
use h3_quinn::quinn;
use h3_quinn::quinn::crypto::rustls::QuicServerConfig;
use http::{header::CONTENT_TYPE, Method, Request, StatusCode};
use portal_board::BoardEndpointSnapshot;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;
use tokio::time::timeout;

pub type BoardError = Box<dyn Error + Send + Sync>;

pub const ALPN: &[u8] = b"h3";

#[path = "board_wire.rs"]
mod board_wire;
#[path = "rendezvous.rs"]
mod rendezvous;

use rendezvous::transport_for_config;
pub use rendezvous::BoardRendezvousProvider;

pub(crate) const BOARD_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const BOARD_ROUND_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct BoardConfig {
    servers: Vec<BoardServerTarget>,
    certificate_path: Option<PathBuf>,
}

#[derive(Clone)]
pub struct BoardServerTarget {
    id: String,
    address: String,
    server_name: String,
}

impl BoardServerTarget {
    pub fn new(
        id: impl Into<String>,
        address: impl Into<String>,
        server_name: impl Into<String>,
    ) -> Result<Self, BoardError> {
        let id = id.into();
        let address = address.into();
        let server_name = server_name.into();
        if id.is_empty() {
            return Err("board server id is empty".into());
        }
        if address.is_empty() {
            return Err("board server address is empty".into());
        }
        if server_name.is_empty() {
            return Err("board server name is empty".into());
        }
        Ok(Self {
            id,
            address,
            server_name,
        })
    }
}

impl BoardConfig {
    pub fn new(
        servers: Vec<BoardServerTarget>,
        certificate_path: Option<&Path>,
    ) -> Result<Self, BoardError> {
        if servers.len() != BOARD_ENDPOINT_COUNT {
            return Err(format!(
                "board configuration does not contain {BOARD_ENDPOINT_COUNT} servers"
            )
            .into());
        }
        let mut ids = HashSet::with_capacity(servers.len());
        for server in &servers {
            if !ids.insert(server.id.as_str()) {
                return Err(format!("duplicate board server id: {}", server.id).into());
            }
        }
        Ok(Self {
            servers,
            certificate_path: certificate_path.map(Path::to_path_buf),
        })
    }

    pub fn diagnostic_host(host: impl Into<String>) -> Result<Self, BoardError> {
        let host = host.into();
        if host.is_empty() || host.contains(['/', ':']) {
            return Err("public board host must be a DNS name without a scheme or port".into());
        }
        Self::new(
            (0..BOARD_ENDPOINT_COUNT)
                .map(|index| {
                    BoardServerTarget::new(
                        format!("board-{index:02}"),
                        format!("{host}:443"),
                        host.clone(),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
            None,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardNodeIdentity {
    pub endpoint: usize,
    pub id: String,
    pub address: String,
    pub server_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardAddressFamily {
    Ipv4,
    Ipv6,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardAddressOutcome {
    Connected,
    InvalidRemoteAddress,
    LocalBindFailed { error: String },
    TimedOut,
    Failed { error: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardAddressAttempt {
    pub address: String,
    pub family: BoardAddressFamily,
    pub elapsed_millis: u128,
    pub outcome: BoardAddressOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardNetworkRestriction {
    DnsResolution,
    Ipv6Unavailable,
    UdpTimeout,
    QuicHandshake,
    Http3,
    BoardResponse,
}

pub fn observed_network_restrictions(
    attempts: &[BoardAddressAttempt],
) -> Vec<BoardNetworkRestriction> {
    let mut restrictions = Vec::new();
    if attempts.iter().any(|attempt| {
        attempt.family == BoardAddressFamily::Ipv6
            && matches!(
                attempt.outcome,
                BoardAddressOutcome::InvalidRemoteAddress
                    | BoardAddressOutcome::LocalBindFailed { .. }
            )
    }) {
        restrictions.push(BoardNetworkRestriction::Ipv6Unavailable);
    }
    if attempts
        .iter()
        .any(|attempt| matches!(attempt.outcome, BoardAddressOutcome::TimedOut))
    {
        restrictions.push(BoardNetworkRestriction::UdpTimeout);
    }
    if attempts.iter().any(|attempt| {
        matches!(
            attempt.outcome,
            BoardAddressOutcome::Failed { .. } | BoardAddressOutcome::LocalBindFailed { .. }
        )
    }) {
        restrictions.push(BoardNetworkRestriction::QuicHandshake);
    }
    restrictions
}

impl std::fmt::Display for BoardNetworkRestriction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::DnsResolution => "dns-resolution",
            Self::Ipv6Unavailable => "ipv6-unavailable",
            Self::UdpTimeout => "udp-timeout",
            Self::QuicHandshake => "quic-handshake",
            Self::Http3 => "http3",
            Self::BoardResponse => "board-response",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardReadState {
    Empty,
    Present {
        bytes: usize,
    },
    Failed {
        restriction: BoardNetworkRestriction,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardReadObservation {
    pub node: BoardNodeIdentity,
    pub elapsed_millis: u128,
    pub attempts: Vec<BoardAddressAttempt>,
    pub digest: Option<String>,
    pub round: Option<u64>,
    pub state: BoardReadState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRoundtripObservation {
    pub node: BoardNodeIdentity,
    pub post_elapsed_millis: u128,
    pub read_elapsed_millis: u128,
    pub post_attempts: Vec<BoardAddressAttempt>,
    pub read_attempts: Vec<BoardAddressAttempt>,
    pub bytes: usize,
}

pub async fn probe_board_reads(
    config: &BoardConfig,
) -> Result<Vec<BoardReadObservation>, BoardError> {
    let transport = transport_for_config(config)?;
    let profile = BoardProfile::standard();
    let mut tasks = JoinSet::new();
    for &endpoint in profile.endpoints() {
        let transport = transport.clone();
        let node = transport.node(endpoint)?;
        tasks.spawn(async move {
            let started = Instant::now();
            match transport.request_detailed(endpoint, None).await {
                Ok(response) => BoardReadObservation {
                    node,
                    elapsed_millis: started.elapsed().as_millis(),
                    attempts: response.attempts,
                    digest: response.body.as_ref().map(|bytes| opaque_digest(bytes)),
                    round: response.body.as_deref().and_then(opaque_round),
                    state: match response.body {
                        Some(bytes) => BoardReadState::Present { bytes: bytes.len() },
                        None => BoardReadState::Empty,
                    },
                },
                Err(error) => BoardReadObservation {
                    node: *error.node,
                    elapsed_millis: started.elapsed().as_millis(),
                    attempts: error.attempts,
                    digest: None,
                    round: None,
                    state: BoardReadState::Failed {
                        restriction: error.restriction,
                        error: error.detail,
                    },
                },
            }
        });
    }
    let mut observations = Vec::with_capacity(BOARD_ENDPOINT_COUNT);
    while let Some(result) = tasks.join_next().await {
        observations.push(result.map_err(|error| format!("board probe task failed: {error}"))?);
    }
    observations.sort_by_key(|observation| observation.node.endpoint);
    Ok(observations)
}

fn opaque_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn opaque_round(bytes: &[u8]) -> Option<u64> {
    bytes.get(..8)?.try_into().ok().map(u64::from_le_bytes)
}

pub async fn probe_board_roundtrip(
    config: &BoardConfig,
    payload: &[u8],
) -> Result<Vec<BoardRoundtripObservation>, BoardError> {
    if payload.is_empty() {
        return Err("board round-trip probe payload must not be empty".into());
    }
    let transport = transport_for_config(config)?;
    let profile = BoardProfile::standard();
    let mut post_tasks = JoinSet::new();
    for &endpoint in profile.endpoints() {
        let transport = transport.clone();
        let payload = payload.to_vec();
        post_tasks.spawn(async move {
            let started = Instant::now();
            let result = transport.request_detailed(endpoint, Some(payload)).await;
            (endpoint.index(), started.elapsed().as_millis(), result)
        });
    }

    let mut post_elapsed_millis = vec![0; BOARD_ENDPOINT_COUNT];
    let mut post_attempts = vec![Vec::new(); BOARD_ENDPOINT_COUNT];
    let mut post_failures = Vec::new();
    while let Some(result) = post_tasks.join_next().await {
        let (endpoint, elapsed_millis, result) =
            result.map_err(|error| format!("board post probe task failed: {error}"))?;
        post_elapsed_millis[endpoint] = elapsed_millis;
        match result {
            Ok(response) => post_attempts[endpoint] = response.attempts,
            Err(error) => post_failures.push(format!("{} after {elapsed_millis}ms", error)),
        }
    }
    if !post_failures.is_empty() {
        return Err(format!(
            "board round-trip posts failed: {}",
            post_failures.join("; ")
        )
        .into());
    }

    let mut read_tasks = JoinSet::new();
    for &endpoint in profile.endpoints() {
        let transport = transport.clone();
        let node = transport.node(endpoint)?;
        read_tasks.spawn(async move {
            let started = Instant::now();
            let result = transport.request_detailed(endpoint, None).await;
            (
                node,
                endpoint.index(),
                started.elapsed().as_millis(),
                result,
            )
        });
    }

    let mut observations = Vec::with_capacity(BOARD_ENDPOINT_COUNT);
    let mut read_failures = Vec::new();
    while let Some(result) = read_tasks.join_next().await {
        let (node, endpoint, elapsed_millis, result) =
            result.map_err(|error| format!("board read probe task failed: {error}"))?;
        match result {
            Ok(response) => match response.snapshot {
                Some(snapshot)
                    if snapshot
                        .slots()
                        .iter()
                        .any(|slot| slot.packet().as_bytes() == payload) =>
                {
                    observations.push(BoardRoundtripObservation {
                        node,
                        post_elapsed_millis: post_elapsed_millis[endpoint],
                        read_elapsed_millis: elapsed_millis,
                        post_attempts: post_attempts[endpoint].clone(),
                        read_attempts: response.attempts,
                        bytes: payload.len(),
                    })
                }
                Some(snapshot) => read_failures.push(format!(
                    "node {} endpoint {endpoint} after {elapsed_millis}ms returned {} slots without the posted payload",
                    node.id,
                    snapshot.slots().len()
                )),
                None => read_failures.push(format!(
                    "node {} endpoint {endpoint} after {elapsed_millis}ms returned empty",
                    node.id
                )),
            },
            Err(error) => read_failures.push(format!("{} after {elapsed_millis}ms", error)),
        }
    }
    if !read_failures.is_empty() {
        return Err(format!(
            "board round-trip reads failed: {}",
            read_failures.join("; ")
        )
        .into());
    }
    observations.sort_by_key(|observation| observation.node.endpoint);
    Ok(observations)
}

fn parse_source_bindings(contents: &str) -> Vec<Option<SocketAddr>> {
    let mut bindings = Vec::new();
    for line in contents.lines() {
        if let Ok(address) = line.trim().parse::<IpAddr>() {
            let binding = Some(SocketAddr::new(address, 0));
            if !bindings.contains(&binding) {
                bindings.push(binding);
            }
        }
    }
    bindings
}

pub fn server_config() -> Result<(quinn::ServerConfig, CertificateDer<'static>), BoardError> {
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let certificate = certified.cert.der().clone();
    let private_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        certified.signing_key.serialize_der(),
    ));
    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], private_key)?;
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    let server_config =
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls_config)?));
    Ok((server_config, certificate))
}

pub fn client_config(rendezvous: &RendezvousContext) -> Result<quinn::ClientConfig, BoardError> {
    let certificate = CertificateDer::from(rendezvous.certificate_der().to_owned());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate)?;
    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)?,
    )))
}

pub fn public_client_config(_server_name: &str) -> Result<quinn::ClientConfig, BoardError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)?,
    )))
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

#[cfg(test)]
mod quorum_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn malformed_packet_cannot_enter_the_quorum_candidate_set() {
        let channel = PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3).unwrap();
        let endpoint = BoardProfile::standard().endpoint(0).unwrap();
        let malformed = BoardPacket::new(vec![0; 24]);

        assert_eq!(
            channel
                .codec(0)
                .decode_with_generation(endpoint, &malformed)
                .unwrap(),
            None
        );
    }

    #[test]
    fn board_server_target_rejects_empty_identity_fields() {
        assert!(BoardServerTarget::new("", "127.0.0.1:443", "localhost").is_err());
        assert!(BoardServerTarget::new("board-00", "", "localhost").is_err());
        assert!(BoardServerTarget::new("board-00", "127.0.0.1:443", "").is_err());
    }

    #[test]
    fn board_config_requires_the_standard_endpoint_count() {
        let server = BoardServerTarget::new("board-00", "127.0.0.1:443", "localhost").unwrap();
        assert!(BoardConfig::new(vec![server], None).is_err());
    }

    #[test]
    fn board_config_rejects_duplicate_endpoint_identities() {
        let servers = (0..BOARD_ENDPOINT_COUNT)
            .map(|_| BoardServerTarget::new("board-00", "127.0.0.1:443", "localhost"))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(BoardConfig::new(servers, None).is_err());
    }

    #[tokio::test]
    async fn reaching_quorum_cancels_unfinished_reads() {
        let mut tasks = JoinSet::new();
        tasks.spawn(async {
            tokio::task::yield_now().await;
        });
        tasks.spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        });

        let _ = tasks.join_next().await;
        rendezvous::cancel_pending_reads(&mut tasks).await;
        assert!(tasks.is_empty());
    }
}
