use std::{
    collections::HashSet,
    error::Error,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bytes::Bytes;
use h3::error::{ConnectionError, StreamError};
use h3_quinn::quinn;
use http::{header::CONTENT_TYPE, Method, Request, Response, StatusCode};
use portal::{
    BoardEndpoint, BoardEndpointService, BoardPacket, BoardProfile, ContinuousDecryption,
    PacketCodec, PortalChannel, ProtocolPayload, RendezvousContext, BOARD_ENDPOINT_COUNT,
};
use portal_compose::BoardManifest;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::task::JoinSet;
use tokio::time::timeout;

type BoardError = Box<dyn Error + Send + Sync>;

#[path = "board_rendezvous.rs"]
mod board_rendezvous;

use board_rendezvous::transport_for_config;
pub use board_rendezvous::BoardRendezvousProvider;

const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";
const BOARD_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const BOARD_ROUND_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const BOARD_ROUND_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct BoardConfig {
    servers: Vec<BoardServerTarget>,
    certificate_path: Option<PathBuf>,
    redundancy_quorum: usize,
}

#[derive(Clone)]
struct BoardServerTarget {
    id: String,
    address: String,
    server_name: String,
}

impl BoardConfig {
    pub(crate) fn diagnostic_host(host: impl Into<String>) -> Result<Self, BoardError> {
        let host = host.into();
        if host.is_empty() || host.contains(['/', ':']) {
            return Err("public board host must be a DNS name without a scheme or port".into());
        }
        Ok(Self {
            servers: (0..BOARD_ENDPOINT_COUNT)
                .map(|index| BoardServerTarget {
                    id: format!("board-{index:02}"),
                    address: format!("{host}:443"),
                    server_name: host.clone(),
                })
                .collect(),
            certificate_path: None,
            redundancy_quorum: BOARD_ENDPOINT_COUNT,
        })
    }

    pub fn from_manifest(
        manifest: &BoardManifest,
        certificate_path: Option<&Path>,
    ) -> Result<Self, BoardError> {
        if manifest.servers.len() != BOARD_ENDPOINT_COUNT {
            return Err("board manifest does not contain 16 servers".into());
        }
        let servers = manifest
            .servers
            .iter()
            .map(|server| BoardServerTarget {
                id: server.id.clone(),
                address: server.address.clone(),
                server_name: server.server_name.clone(),
            })
            .collect();
        Ok(Self {
            servers,
            certificate_path: certificate_path.map(Path::to_path_buf),
            redundancy_quorum: manifest.policy.redundancy.quorum,
        })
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
            Ok(response) => match response.body {
                Some(bytes) if bytes == payload => {
                    observations.push(BoardRoundtripObservation {
                        node,
                        post_elapsed_millis: post_elapsed_millis[endpoint],
                        read_elapsed_millis: elapsed_millis,
                        post_attempts: post_attempts[endpoint].clone(),
                        read_attempts: response.attempts,
                        bytes: bytes.len(),
                    })
                }
                Some(_) => read_failures.push(format!(
                    "node {} endpoint {endpoint} after {elapsed_millis}ms returned a different payload",
                    node.id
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

#[cfg(test)]
mod quorum_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn quorum_accepts_matching_full_packet_replicas() {
        let payload = ProtocolPayload::new(b"rendezvous".to_vec());
        let mut candidates = Vec::new();

        assert_eq!(
            board_rendezvous::select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            None
        );
        assert_eq!(
            board_rendezvous::select_quorum_candidate(
                &mut candidates,
                (7, 4, ProtocolPayload::new(b"conflict".to_vec())),
                3,
            ),
            None
        );
        assert_eq!(
            board_rendezvous::select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            None
        );
        assert_eq!(
            board_rendezvous::select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            Some((7, 4, payload))
        );
    }

    #[test]
    fn quorum_does_not_accept_loss_or_a_mismatched_round() {
        let mut candidates = Vec::new();
        let payload = ProtocolPayload::new(b"rendezvous".to_vec());

        assert_eq!(
            board_rendezvous::select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            None
        );
        assert_eq!(
            board_rendezvous::select_quorum_candidate(&mut candidates, (7, 5, payload), 3),
            None
        );
        assert_eq!(candidates.len(), 2);
    }

    #[test]
    fn read_selection_prefers_highest_quorum_round_over_stale_quorum() {
        let stale = ProtocolPayload::new(b"stale".to_vec());
        let fresh = ProtocolPayload::new(b"fresh".to_vec());
        let candidates = vec![
            (9, 33, stale.clone()),
            (9, 33, stale.clone()),
            (9, 33, stale),
            (9, 34, fresh.clone()),
            (9, 34, fresh.clone()),
            (9, 34, fresh.clone()),
        ];

        assert_eq!(
            board_rendezvous::select_highest_quorum_candidate(&candidates, 3),
            Some((9, 34, fresh))
        );
    }

    #[test]
    fn publication_quorum_counts_distinct_endpoints_not_source_heads() {
        let mut confirmations = HashSet::new();
        let profile = BoardProfile::standard();
        let endpoint = profile.endpoint(0).unwrap();

        assert!(!board_rendezvous::record_endpoint_confirmation(
            &mut confirmations,
            endpoint,
            3
        ));
        assert!(!board_rendezvous::record_endpoint_confirmation(
            &mut confirmations,
            endpoint,
            3
        ));
        assert!(!board_rendezvous::record_endpoint_confirmation(
            &mut confirmations,
            profile.endpoint(1).unwrap(),
            3
        ));
        assert!(board_rendezvous::record_endpoint_confirmation(
            &mut confirmations,
            profile.endpoint(2).unwrap(),
            3
        ));
    }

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
        board_rendezvous::cancel_pending_reads(&mut tasks).await;
        assert!(tasks.is_empty());
    }
}

struct BoardState {
    services: [BoardEndpointService; BOARD_ENDPOINT_COUNT],
}

impl BoardState {
    fn new() -> Self {
        let profile = BoardProfile::standard();
        Self {
            services: std::array::from_fn(|index| {
                BoardEndpointService::new(profile.endpoints()[index])
            }),
        }
    }
}

pub async fn run_board(listen: SocketAddr, certificate_path: &Path) -> Result<(), BoardError> {
    let (server_config, certificate) = super::server_config()?;
    super::write_certificate(certificate_path, &certificate)?;
    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    let state = Arc::new(Mutex::new(BoardState::new()));
    println!("board service listening on {listen}");
    println!("board certificate: {}", certificate_path.display());

    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = serve_board_connection(incoming, state).await {
                eprintln!("board connection failed: {error}");
            }
        });
    }

    endpoint.wait_idle().await;
    Ok(())
}

async fn serve_board_connection(
    incoming: quinn::Incoming,
    state: Arc<Mutex<BoardState>>,
) -> Result<(), BoardError> {
    let connection = incoming.await?;
    let mut h3_connection =
        h3::server::Connection::new(h3_quinn::Connection::new(connection)).await?;
    loop {
        match h3_connection.accept().await {
            Ok(Some(resolver)) => handle_board_request(resolver, state.clone()).await?,
            Ok(None) => break,
            Err(error) if error.is_h3_no_error() => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn handle_board_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    state: Arc<Mutex<BoardState>>,
) -> Result<(), BoardError>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    let suffix = request
        .uri()
        .path()
        .strip_prefix(BOARD_PATH_PREFIX)
        .ok_or("invalid board endpoint path")?;
    let (index_text, operation) = suffix
        .split_once('/')
        .ok_or("invalid board endpoint operation")?;
    let index = index_text.parse::<usize>()?;
    if index >= BOARD_ENDPOINT_COUNT {
        send_board_response(&mut stream, StatusCode::BAD_REQUEST, None).await?;
        return Ok(());
    }

    match operation {
        "post" => {
            let body = super::collect_server_body(&mut stream).await?;
            state.lock().await.services[index].post(BoardPacket::new(body));
            send_board_response(&mut stream, StatusCode::NO_CONTENT, None).await?;
        }
        "read" => {
            let packet = state.lock().await.services[index].read();
            send_board_response(
                &mut stream,
                if packet.is_some() {
                    StatusCode::OK
                } else {
                    StatusCode::NO_CONTENT
                },
                packet.map(|packet| packet.as_bytes().to_vec()),
            )
            .await?;
        }
        _ => send_board_response(&mut stream, StatusCode::METHOD_NOT_ALLOWED, None).await?,
    }

    Ok(())
}

async fn send_board_response<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    status: StatusCode,
    body: Option<Vec<u8>>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    let mut response = Response::new(());
    *response.status_mut() = status;
    stream.send_response(response).await?;
    if let Some(body) = body {
        stream.send_data(Bytes::from(body)).await?;
    }
    match stream.finish().await {
        Ok(()) => {}
        Err(StreamError::RemoteTerminate { code, .. }) if code == h3::error::Code::H3_NO_ERROR => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_source_bindings;
    use std::net::SocketAddr;

    #[test]
    fn source_bindings_are_strict_and_deduplicated() {
        assert_eq!(
            parse_source_bindings("192.0.2.10\n192.0.2.10\nnot-an-address\n2001:db8::10\n"),
            vec![
                Some("192.0.2.10:0".parse::<SocketAddr>().unwrap()),
                Some("[2001:db8::10]:0".parse::<SocketAddr>().unwrap()),
            ]
        );
        assert!(parse_source_bindings("").is_empty());
    }
}
