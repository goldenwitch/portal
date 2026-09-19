use std::{
    collections::HashSet,
    error::Error,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use crate::trust::CanonicalName;
use crate::{BoardProfile, BOARD_ENDPOINT_COUNT};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;

pub type BoardError = Box<dyn Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardConfigError {
    EmptyWellKnownHost,
    InvalidWellKnownHost,
    UppercaseInWellKnownHost,
    WhitespaceInWellKnownHost,
    SchemeInWellKnownHost,
    UserinfoInWellKnownHost,
    PortInWellKnownHost,
    PathInWellKnownHost,
    QueryInWellKnownHost,
    FragmentInWellKnownHost,
    TrailingDotInWellKnownHost,
    ZeroPort,
}

impl std::fmt::Display for BoardConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::EmptyWellKnownHost => "well-known board host is empty",
            Self::InvalidWellKnownHost => "well-known board host is invalid",
            Self::UppercaseInWellKnownHost => "well-known board host must be lowercase",
            Self::WhitespaceInWellKnownHost => "well-known board host contains whitespace",
            Self::SchemeInWellKnownHost => "well-known board host must not contain a scheme",
            Self::UserinfoInWellKnownHost => "well-known board host must not contain userinfo",
            Self::PortInWellKnownHost => "well-known board host must not contain a port",
            Self::PathInWellKnownHost => "well-known board host must not contain a path",
            Self::QueryInWellKnownHost => "well-known board host must not contain a query",
            Self::FragmentInWellKnownHost => "well-known board host must not contain a fragment",
            Self::TrailingDotInWellKnownHost => {
                "well-known board host must not have a trailing dot"
            }
            Self::ZeroPort => "well-known board port must not be zero",
        })
    }
}

impl Error for BoardConfigError {}

#[derive(Debug)]
pub struct BoardDiscoveryError(pub(crate) BoardError);

impl std::fmt::Display for BoardDiscoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Error for BoardDiscoveryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.0.as_ref())
    }
}

impl From<BoardError> for BoardDiscoveryError {
    fn from(error: BoardError) -> Self {
        Self(error)
    }
}

mod board_wire;
mod rendezvous;

pub use board_wire::{decode_snapshot, encode_snapshot};
use rendezvous::transport_for_config;
pub use rendezvous::{BoardRendezvousProvider, NoTelemetry, PortalTelemetry};

// board.md §Board configuration fixes five-second requests and one-second publication windows.
pub(crate) const BOARD_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const BOARD_ROUND_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct BoardConfig {
    servers: Vec<BoardServerTarget>,
}

#[derive(Clone)]
pub struct BoardServerTarget {
    id: String,
    address: String,
}

impl BoardServerTarget {
    pub fn new(id: impl Into<String>, address: impl Into<String>) -> Result<Self, BoardError> {
        let id = id.into();
        let address = address.into();
        if id.is_empty() {
            return Err("board server id is empty".into());
        }
        if address.is_empty() {
            return Err("board server address is empty".into());
        }
        Ok(Self { id, address })
    }

    fn node_identity(&self, endpoint: usize) -> BoardNodeIdentity {
        BoardNodeIdentity {
            endpoint,
            id: self.id.clone(),
            address: self.address.clone(),
        }
    }
}

impl BoardConfig {
    pub fn new(servers: Vec<BoardServerTarget>) -> Result<Self, BoardError> {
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
        Ok(Self { servers })
    }

    pub fn well_known_host(host: impl Into<String>) -> Result<Self, BoardError> {
        Self::well_known_host_at(host, 80)
    }

    pub fn well_known_host_at(host: impl Into<String>, port: u16) -> Result<Self, BoardError> {
        let host = host.into();
        validate_well_known_host(&host)?;
        if port == 0 {
            return Err(BoardConfigError::ZeroPort.into());
        }
        Self::new(
            (0..BOARD_ENDPOINT_COUNT)
                .map(|index| {
                    BoardServerTarget::new(format!("board-{index:02}"), format!("{host}:{port}"))
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
    }
}

fn validate_well_known_host(host: &str) -> Result<(), BoardConfigError> {
    if host.is_empty() {
        return Err(BoardConfigError::EmptyWellKnownHost);
    }
    if host.chars().any(char::is_whitespace) {
        return Err(BoardConfigError::WhitespaceInWellKnownHost);
    }
    if host.contains("://") {
        return Err(BoardConfigError::SchemeInWellKnownHost);
    }
    if host.contains('@') {
        return Err(BoardConfigError::UserinfoInWellKnownHost);
    }
    if host.contains('?') {
        return Err(BoardConfigError::QueryInWellKnownHost);
    }
    if host.contains('#') {
        return Err(BoardConfigError::FragmentInWellKnownHost);
    }
    if host.contains('/') {
        return Err(BoardConfigError::PathInWellKnownHost);
    }
    if host.ends_with('.') {
        return Err(BoardConfigError::TrailingDotInWellKnownHost);
    }
    if host.chars().any(|character| character.is_ascii_uppercase()) {
        return Err(BoardConfigError::UppercaseInWellKnownHost);
    }
    if let Ok(address) = host.parse::<IpAddr>() {
        if address.is_ipv4() {
            return Ok(());
        }
        return Err(BoardConfigError::InvalidWellKnownHost);
    }
    if host.starts_with('[') || host.ends_with(']') {
        let Some(ipv6) = host
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
        else {
            if host.contains(']') {
                return Err(BoardConfigError::PortInWellKnownHost);
            }
            return Err(BoardConfigError::InvalidWellKnownHost);
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_ok() {
            return Ok(());
        }
        return Err(BoardConfigError::InvalidWellKnownHost);
    }
    if host.contains(':') {
        return Err(BoardConfigError::PortInWellKnownHost);
    }
    CanonicalName::parse(host)
        .map(|_| ())
        .map_err(|_| BoardConfigError::InvalidWellKnownHost)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardNodeIdentity {
    pub endpoint: usize,
    pub id: String,
    pub address: String,
}

pub(crate) fn wildcard_bind_for(address: SocketAddr) -> SocketAddr {
    if address.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0; 8], 0))
    }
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
    QuicTimeout,
    QuicHandshake,
    Request,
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
        restrictions.push(BoardNetworkRestriction::QuicTimeout);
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
            Self::QuicTimeout => "quic-timeout",
            Self::QuicHandshake => "quic-handshake",
            Self::Request => "request",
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
            let result = transport.request_detailed(endpoint, None).await;
            observe_board_read(node, started.elapsed().as_millis(), result)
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

fn observe_board_read(
    node: BoardNodeIdentity,
    elapsed_millis: u128,
    result: Result<rendezvous::BoardRequestResponse, rendezvous::BoardRequestError>,
) -> BoardReadObservation {
    match result {
        Ok(response) => {
            let (digest, state) = match response.body {
                Some(bytes) => (
                    Some(opaque_digest(&bytes)),
                    BoardReadState::Present { bytes: bytes.len() },
                ),
                None => (None, BoardReadState::Empty),
            };
            BoardReadObservation {
                node,
                elapsed_millis,
                attempts: response.attempts,
                digest,
                state,
            }
        }
        Err(error) => BoardReadObservation {
            node: *error.node,
            elapsed_millis,
            attempts: error.attempts,
            digest: None,
            state: BoardReadState::Failed {
                restriction: error.restriction,
                error: error.detail,
            },
        },
    }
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

#[cfg(test)]
mod quorum_tests {
    use crate::{BoardEndpoint, BoardEndpointSnapshot, BoardPacket, BoardSlotRecord};

    use super::*;

    fn encoded_snapshot(records: &[(u8, u64, &[u8])]) -> Vec<u8> {
        let endpoint = BoardEndpoint::from_index(0).unwrap();
        let slots = records
            .iter()
            .map(|(slot, revision, packet)| {
                BoardSlotRecord::new(
                    usize::from(*slot),
                    *revision,
                    BoardPacket::padded(packet).unwrap(),
                )
                .unwrap()
            })
            .collect();
        encode_snapshot(&BoardEndpointSnapshot::new(endpoint, slots).unwrap())
    }

    fn read_response(
        endpoint: BoardEndpoint,
        body: Option<Vec<u8>>,
    ) -> rendezvous::BoardRequestResponse {
        let snapshot = body
            .as_deref()
            .map(|body| decode_snapshot(endpoint, body).unwrap());
        rendezvous::BoardRequestResponse {
            body,
            snapshot,
            attempts: Vec::new(),
        }
    }

    fn test_node() -> BoardNodeIdentity {
        BoardNodeIdentity {
            endpoint: 0,
            id: "board-00".to_owned(),
            address: "127.0.0.1:80".to_owned(),
        }
    }

    #[test]
    fn empty_read_response_is_observed_as_empty() {
        let node = test_node();
        let observation = observe_board_read(
            node.clone(),
            7,
            Ok(read_response(BoardEndpoint::from_index(0).unwrap(), None)),
        );

        assert_eq!(
            observation,
            BoardReadObservation {
                node,
                elapsed_millis: 7,
                attempts: Vec::new(),
                digest: None,
                state: BoardReadState::Empty,
            }
        );
    }

    #[test]
    fn arbitrary_single_packet_snapshot_keeps_framing_out_of_observation() {
        let node = test_node();
        let packet = [0xde, 0xad, 0xbe, 0xef, 0x00, 0xff, 0x42];
        let body = encoded_snapshot(&[(0, 1, &packet)]);
        let observation = observe_board_read(
            node.clone(),
            11,
            Ok(read_response(
                BoardEndpoint::from_index(0).unwrap(),
                Some(body.clone()),
            )),
        );

        assert_eq!(
            observation,
            BoardReadObservation {
                node,
                elapsed_millis: 11,
                attempts: Vec::new(),
                digest: Some(opaque_digest(&body)),
                state: BoardReadState::Present { bytes: body.len() },
            }
        );
    }

    #[test]
    fn multi_slot_snapshot_keeps_all_framing_out_of_observation() {
        let node = test_node();
        let first_packet = [0x10, 0x20, 0x30];
        let second_packet = [0x90, 0x80, 0x70, 0x60];
        let body = encoded_snapshot(&[(2, 17, &first_packet), (9, 42, &second_packet)]);
        let response = read_response(BoardEndpoint::from_index(0).unwrap(), Some(body.clone()));
        assert_eq!(response.snapshot.as_ref().unwrap().slots().len(), 2);

        let observation = observe_board_read(node.clone(), 13, Ok(response));

        assert_eq!(
            observation,
            BoardReadObservation {
                node,
                elapsed_millis: 13,
                attempts: Vec::new(),
                digest: Some(opaque_digest(&body)),
                state: BoardReadState::Present { bytes: body.len() },
            }
        );
    }

    #[test]
    fn malformed_bootstrap_cannot_enter_the_v2_path() {
        assert_eq!(
            crate::RendezvousContext::decode_board_payload(&[0; 24]),
            Err(crate::ProtocolError::UnsupportedVersion)
        );
    }

    #[test]
    fn board_server_target_rejects_empty_identity_fields() {
        assert!(BoardServerTarget::new("", "127.0.0.1:80").is_err());
        assert!(BoardServerTarget::new("board-00", "").is_err());
    }

    #[test]
    fn board_config_requires_the_standard_endpoint_count() {
        let server = BoardServerTarget::new("board-00", "127.0.0.1:80").unwrap();
        assert!(BoardConfig::new(vec![server]).is_err());
    }

    #[test]
    fn board_config_rejects_duplicate_endpoint_identities() {
        let servers = (0..BOARD_ENDPOINT_COUNT)
            .map(|_| BoardServerTarget::new("board-00", "127.0.0.1:80"))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(BoardConfig::new(servers).is_err());
    }

    #[test]
    fn well_known_host_expands_one_origin_to_all_logical_endpoints() {
        let config = BoardConfig::well_known_host_at("boards.example.test", 8080).unwrap();
        assert_eq!(config.servers.len(), BOARD_ENDPOINT_COUNT);
        assert_eq!(config.servers[0].id, "board-00");
        assert_eq!(config.servers[0].address, "boards.example.test:8080");
        assert_eq!(config.servers[15].id, "board-15");
    }

    #[test]
    fn well_known_host_accepts_ipv4_and_bracketed_ipv6() {
        let ipv4 = BoardConfig::well_known_host_at("127.0.0.1", 4646).unwrap();
        assert_eq!(ipv4.servers[0].address, "127.0.0.1:4646");
        let ipv6 = BoardConfig::well_known_host_at("[2001:db8::1]", 4646).unwrap();
        assert_eq!(ipv6.servers[0].address, "[2001:db8::1]:4646");
    }

    #[test]
    fn well_known_host_rejects_ambiguous_or_noncanonical_forms() {
        for host in [
            " ",
            "bad host",
            "host?query",
            "host#fragment",
            "https://host",
            "user@host",
            "host:8080",
            "host/path",
            "host.",
            "2001:db8::1",
            "[not-an-ip]",
        ] {
            assert!(BoardConfig::well_known_host(host).is_err(), "{host}");
        }
        assert!(BoardConfig::well_known_host_at("boards.example.test", 0).is_err());
    }

    #[test]
    fn well_known_host_rejections_keep_typed_reasons() {
        let cases = [
            ("", BoardConfigError::EmptyWellKnownHost),
            ("bad host", BoardConfigError::WhitespaceInWellKnownHost),
            ("https://host", BoardConfigError::SchemeInWellKnownHost),
            ("user@host", BoardConfigError::UserinfoInWellKnownHost),
            ("host:8080", BoardConfigError::PortInWellKnownHost),
            ("host/path", BoardConfigError::PathInWellKnownHost),
            ("host?query", BoardConfigError::QueryInWellKnownHost),
            ("host#fragment", BoardConfigError::FragmentInWellKnownHost),
            ("host.", BoardConfigError::TrailingDotInWellKnownHost),
            ("Host.test", BoardConfigError::UppercaseInWellKnownHost),
        ];
        for (host, expected) in cases {
            let error = BoardConfig::well_known_host(host).err().unwrap();
            assert_eq!(
                error.downcast_ref::<BoardConfigError>(),
                Some(&expected),
                "{host}"
            );
        }
        let error = BoardConfig::well_known_host_at("boards.example.test", 0)
            .err()
            .unwrap();
        assert_eq!(
            error.downcast_ref::<BoardConfigError>(),
            Some(&BoardConfigError::ZeroPort)
        );
    }

    #[tokio::test]
    async fn reaching_quorum_cancels_unfinished_reads() {
        let mut tasks = JoinSet::new();
        tasks.spawn(async {
            tokio::task::yield_now().await;
        });
        tasks.spawn(async {
            std::future::pending::<()>().await;
        });

        let _ = tasks.join_next().await;
        rendezvous::cancel_pending_reads(&mut tasks).await;
        assert!(tasks.is_empty());
    }
}
