use std::{
    collections::HashSet,
    error::Error,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use crate::trust::CanonicalName;
use crate::{DropspotCommunityProfile, DROPSPOT_COMMUNITY_SIZE};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;

pub type DropspotError = Box<dyn Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropspotCommunityConfigError {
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

impl std::fmt::Display for DropspotCommunityConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::EmptyWellKnownHost => "well-known community host is empty",
            Self::InvalidWellKnownHost => "well-known community host is invalid",
            Self::UppercaseInWellKnownHost => "well-known community host must be lowercase",
            Self::WhitespaceInWellKnownHost => "well-known community host contains whitespace",
            Self::SchemeInWellKnownHost => "well-known community host must not contain a scheme",
            Self::UserinfoInWellKnownHost => "well-known community host must not contain userinfo",
            Self::PortInWellKnownHost => "well-known community host must not contain a port",
            Self::PathInWellKnownHost => "well-known community host must not contain a path",
            Self::QueryInWellKnownHost => "well-known community host must not contain a query",
            Self::FragmentInWellKnownHost => {
                "well-known community host must not contain a fragment"
            }
            Self::TrailingDotInWellKnownHost => {
                "well-known community host must not have a trailing dot"
            }
            Self::ZeroPort => "well-known community port must not be zero",
        })
    }
}

impl Error for DropspotCommunityConfigError {}

#[derive(Debug)]
pub struct DropspotDiscoveryError(pub(crate) DropspotError);

impl std::fmt::Display for DropspotDiscoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Error for DropspotDiscoveryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.0.as_ref())
    }
}

impl From<DropspotError> for DropspotDiscoveryError {
    fn from(error: DropspotError) -> Self {
        Self(error)
    }
}

mod dropspot_wire;
mod h3;
mod provider;
#[cfg(test)]
mod tests;

pub use dropspot_wire::{decode_snapshot, encode_snapshot};
use provider::transport_for_config;
pub use provider::{DropspotRendezvousProvider, NoTelemetry, PortalTelemetry};

// Community configuration fixes five-second requests and one-second publication windows.
pub(crate) const DROPSPOT_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const DROPSPOT_ROUND_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct DropspotCommunityConfig {
    servers: Vec<DropspotServerTarget>,
}

#[derive(Clone)]
pub struct DropspotServerTarget {
    id: String,
    address: String,
}

impl DropspotServerTarget {
    pub fn new(id: impl Into<String>, address: impl Into<String>) -> Result<Self, DropspotError> {
        let id = id.into();
        let address = address.into();
        if id.is_empty() {
            return Err("dropspot server id is empty".into());
        }
        if address.is_empty() {
            return Err("dropspot server address is empty".into());
        }
        Ok(Self { id, address })
    }

    fn node_identity(&self, endpoint: usize) -> DropspotNodeIdentity {
        DropspotNodeIdentity {
            endpoint,
            id: self.id.clone(),
            address: self.address.clone(),
        }
    }
}

impl DropspotCommunityConfig {
    pub fn new(servers: Vec<DropspotServerTarget>) -> Result<Self, DropspotError> {
        if servers.len() != DROPSPOT_COMMUNITY_SIZE {
            return Err(format!(
                "community configuration does not contain {DROPSPOT_COMMUNITY_SIZE} servers"
            )
            .into());
        }
        let mut ids = HashSet::with_capacity(servers.len());
        for server in &servers {
            if !ids.insert(server.id.as_str()) {
                return Err(format!("duplicate dropspot server id: {}", server.id).into());
            }
        }
        Ok(Self { servers })
    }

    pub fn well_known_host(host: impl Into<String>) -> Result<Self, DropspotError> {
        Self::well_known_host_at(host, 80)
    }

    pub fn well_known_host_at(host: impl Into<String>, port: u16) -> Result<Self, DropspotError> {
        let host = host.into();
        validate_well_known_host(&host)?;
        if port == 0 {
            return Err(DropspotCommunityConfigError::ZeroPort.into());
        }
        Self::new(
            (0..DROPSPOT_COMMUNITY_SIZE)
                .map(|index| {
                    DropspotServerTarget::new(
                        format!("dropspot-{index:02}"),
                        format!("{host}:{port}"),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
    }
}

fn validate_well_known_host(host: &str) -> Result<(), DropspotCommunityConfigError> {
    if host.is_empty() {
        return Err(DropspotCommunityConfigError::EmptyWellKnownHost);
    }
    if host.chars().any(char::is_whitespace) {
        return Err(DropspotCommunityConfigError::WhitespaceInWellKnownHost);
    }
    if host.contains("://") {
        return Err(DropspotCommunityConfigError::SchemeInWellKnownHost);
    }
    if host.contains('@') {
        return Err(DropspotCommunityConfigError::UserinfoInWellKnownHost);
    }
    if host.contains('?') {
        return Err(DropspotCommunityConfigError::QueryInWellKnownHost);
    }
    if host.contains('#') {
        return Err(DropspotCommunityConfigError::FragmentInWellKnownHost);
    }
    if host.contains('/') {
        return Err(DropspotCommunityConfigError::PathInWellKnownHost);
    }
    if host.ends_with('.') {
        return Err(DropspotCommunityConfigError::TrailingDotInWellKnownHost);
    }
    if host.chars().any(|character| character.is_ascii_uppercase()) {
        return Err(DropspotCommunityConfigError::UppercaseInWellKnownHost);
    }
    if let Ok(address) = host.parse::<IpAddr>() {
        if address.is_ipv4() {
            return Ok(());
        }
        return Err(DropspotCommunityConfigError::InvalidWellKnownHost);
    }
    if host.starts_with('[') || host.ends_with(']') {
        let Some(ipv6) = host
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
        else {
            if host.contains(']') {
                return Err(DropspotCommunityConfigError::PortInWellKnownHost);
            }
            return Err(DropspotCommunityConfigError::InvalidWellKnownHost);
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_ok() {
            return Ok(());
        }
        return Err(DropspotCommunityConfigError::InvalidWellKnownHost);
    }
    if host.contains(':') {
        return Err(DropspotCommunityConfigError::PortInWellKnownHost);
    }
    CanonicalName::parse(host)
        .map(|_| ())
        .map_err(|_| DropspotCommunityConfigError::InvalidWellKnownHost)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotNodeIdentity {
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
pub enum DropspotAddressFamily {
    Ipv4,
    Ipv6,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropspotAddressOutcome {
    Connected,
    InvalidRemoteAddress,
    LocalBindFailed { error: String },
    TimedOut,
    Failed { error: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotAddressAttempt {
    pub address: String,
    pub family: DropspotAddressFamily,
    pub elapsed_millis: u128,
    pub outcome: DropspotAddressOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropspotNetworkRestriction {
    DnsResolution,
    Ipv6Unavailable,
    QuicTimeout,
    QuicHandshake,
    Request,
    DropspotResponse,
}

pub fn observed_network_restrictions(
    attempts: &[DropspotAddressAttempt],
) -> Vec<DropspotNetworkRestriction> {
    let mut restrictions = Vec::new();
    if attempts.iter().any(|attempt| {
        attempt.family == DropspotAddressFamily::Ipv6
            && matches!(
                attempt.outcome,
                DropspotAddressOutcome::InvalidRemoteAddress
                    | DropspotAddressOutcome::LocalBindFailed { .. }
            )
    }) {
        restrictions.push(DropspotNetworkRestriction::Ipv6Unavailable);
    }
    if attempts
        .iter()
        .any(|attempt| matches!(attempt.outcome, DropspotAddressOutcome::TimedOut))
    {
        restrictions.push(DropspotNetworkRestriction::QuicTimeout);
    }
    if attempts.iter().any(|attempt| {
        matches!(
            attempt.outcome,
            DropspotAddressOutcome::Failed { .. } | DropspotAddressOutcome::LocalBindFailed { .. }
        )
    }) {
        restrictions.push(DropspotNetworkRestriction::QuicHandshake);
    }
    restrictions
}

impl std::fmt::Display for DropspotNetworkRestriction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::DnsResolution => "dns-resolution",
            Self::Ipv6Unavailable => "ipv6-unavailable",
            Self::QuicTimeout => "quic-timeout",
            Self::QuicHandshake => "quic-handshake",
            Self::Request => "request",
            Self::DropspotResponse => "dropspot-response",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropspotReadState {
    Empty,
    Present {
        bytes: usize,
    },
    Failed {
        restriction: DropspotNetworkRestriction,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotReadObservation {
    pub node: DropspotNodeIdentity,
    pub elapsed_millis: u128,
    pub attempts: Vec<DropspotAddressAttempt>,
    pub digest: Option<String>,
    pub state: DropspotReadState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotRoundtripObservation {
    pub node: DropspotNodeIdentity,
    pub post_elapsed_millis: u128,
    pub read_elapsed_millis: u128,
    pub post_attempts: Vec<DropspotAddressAttempt>,
    pub read_attempts: Vec<DropspotAddressAttempt>,
    pub bytes: usize,
}

pub async fn probe_dropspot_reads(
    config: &DropspotCommunityConfig,
) -> Result<Vec<DropspotReadObservation>, DropspotError> {
    let transport = transport_for_config(config)?;
    let profile = DropspotCommunityProfile::standard();
    let mut tasks = JoinSet::new();
    for &endpoint in profile.endpoints() {
        let transport = transport.clone();
        let node = transport.node(endpoint)?;
        tasks.spawn(async move {
            let started = Instant::now();
            let result = transport.request_detailed(endpoint, None).await;
            observe_dropspot_read(node, started.elapsed().as_millis(), result)
        });
    }
    let mut observations = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
    while let Some(result) = tasks.join_next().await {
        observations.push(result.map_err(|error| format!("dropspot probe task failed: {error}"))?);
    }
    observations.sort_by_key(|observation| observation.node.endpoint);
    Ok(observations)
}

fn opaque_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn observe_dropspot_read(
    node: DropspotNodeIdentity,
    elapsed_millis: u128,
    result: Result<h3::DropspotRequestResponse, h3::DropspotRequestError>,
) -> DropspotReadObservation {
    match result {
        Ok(response) => {
            let (digest, state) = match response.body {
                Some(bytes) => (
                    Some(opaque_digest(&bytes)),
                    DropspotReadState::Present { bytes: bytes.len() },
                ),
                None => (None, DropspotReadState::Empty),
            };
            DropspotReadObservation {
                node,
                elapsed_millis,
                attempts: response.attempts,
                digest,
                state,
            }
        }
        Err(error) => DropspotReadObservation {
            node: *error.node,
            elapsed_millis,
            attempts: error.attempts,
            digest: None,
            state: DropspotReadState::Failed {
                restriction: error.restriction,
                error: error.detail,
            },
        },
    }
}

pub async fn probe_dropspot_roundtrip(
    config: &DropspotCommunityConfig,
    payload: &[u8],
) -> Result<Vec<DropspotRoundtripObservation>, DropspotError> {
    if payload.is_empty() {
        return Err("dropspot round-trip probe payload must not be empty".into());
    }
    let transport = transport_for_config(config)?;
    let profile = DropspotCommunityProfile::standard();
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

    let mut post_elapsed_millis = vec![0; DROPSPOT_COMMUNITY_SIZE];
    let mut post_attempts = vec![Vec::new(); DROPSPOT_COMMUNITY_SIZE];
    let mut post_failures = Vec::new();
    while let Some(result) = post_tasks.join_next().await {
        let (endpoint, elapsed_millis, result) =
            result.map_err(|error| format!("dropspot post probe task failed: {error}"))?;
        post_elapsed_millis[endpoint] = elapsed_millis;
        match result {
            Ok(response) => post_attempts[endpoint] = response.attempts,
            Err(error) => post_failures.push(format!("{} after {elapsed_millis}ms", error)),
        }
    }
    if !post_failures.is_empty() {
        return Err(format!(
            "dropspot round-trip posts failed: {}",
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

    let mut observations = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
    let mut read_failures = Vec::new();
    while let Some(result) = read_tasks.join_next().await {
        let (node, endpoint, elapsed_millis, result) =
            result.map_err(|error| format!("dropspot read probe task failed: {error}"))?;
        match result {
            Ok(response) => match response.snapshot {
                Some(snapshot)
                    if snapshot
                        .slots()
                        .iter()
                        .any(|slot| slot.packet().as_bytes() == payload) =>
                {
                    observations.push(DropspotRoundtripObservation {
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
            "dropspot round-trip reads failed: {}",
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
    use crate::{DropspotEndpoint, DropspotEndpointSnapshot, DropspotPacket, DropspotSlotRecord};

    use super::*;

    fn encoded_snapshot(records: &[(u8, u64, &[u8])]) -> Vec<u8> {
        let endpoint = DropspotEndpoint::from_index(0).unwrap();
        let slots = records
            .iter()
            .map(|(slot, revision, packet)| {
                DropspotSlotRecord::new(
                    usize::from(*slot),
                    *revision,
                    DropspotPacket::padded(packet).unwrap(),
                )
                .unwrap()
            })
            .collect();
        encode_snapshot(&DropspotEndpointSnapshot::new(endpoint, slots).unwrap())
    }

    fn read_response(
        endpoint: DropspotEndpoint,
        body: Option<Vec<u8>>,
    ) -> h3::DropspotRequestResponse {
        let snapshot = body
            .as_deref()
            .map(|body| decode_snapshot(endpoint, body).unwrap());
        h3::DropspotRequestResponse {
            body,
            snapshot,
            attempts: Vec::new(),
        }
    }

    fn test_node() -> DropspotNodeIdentity {
        DropspotNodeIdentity {
            endpoint: 0,
            id: "dropspot-00".to_owned(),
            address: "127.0.0.1:80".to_owned(),
        }
    }

    #[test]
    fn empty_read_response_is_observed_as_empty() {
        let node = test_node();
        let observation = observe_dropspot_read(
            node.clone(),
            7,
            Ok(read_response(
                DropspotEndpoint::from_index(0).unwrap(),
                None,
            )),
        );

        assert_eq!(
            observation,
            DropspotReadObservation {
                node,
                elapsed_millis: 7,
                attempts: Vec::new(),
                digest: None,
                state: DropspotReadState::Empty,
            }
        );
    }

    #[test]
    fn arbitrary_single_packet_snapshot_keeps_framing_out_of_observation() {
        let node = test_node();
        let packet = [0xde, 0xad, 0xbe, 0xef, 0x00, 0xff, 0x42];
        let body = encoded_snapshot(&[(0, 1, &packet)]);
        let observation = observe_dropspot_read(
            node.clone(),
            11,
            Ok(read_response(
                DropspotEndpoint::from_index(0).unwrap(),
                Some(body.clone()),
            )),
        );

        assert_eq!(
            observation,
            DropspotReadObservation {
                node,
                elapsed_millis: 11,
                attempts: Vec::new(),
                digest: Some(opaque_digest(&body)),
                state: DropspotReadState::Present { bytes: body.len() },
            }
        );
    }

    #[test]
    fn multi_slot_snapshot_keeps_all_framing_out_of_observation() {
        let node = test_node();
        let first_packet = [0x10, 0x20, 0x30];
        let second_packet = [0x90, 0x80, 0x70, 0x60];
        let body = encoded_snapshot(&[(2, 17, &first_packet), (9, 42, &second_packet)]);
        let response = read_response(DropspotEndpoint::from_index(0).unwrap(), Some(body.clone()));
        assert_eq!(response.snapshot.as_ref().unwrap().slots().len(), 2);

        let observation = observe_dropspot_read(node.clone(), 13, Ok(response));

        assert_eq!(
            observation,
            DropspotReadObservation {
                node,
                elapsed_millis: 13,
                attempts: Vec::new(),
                digest: Some(opaque_digest(&body)),
                state: DropspotReadState::Present { bytes: body.len() },
            }
        );
    }

    #[test]
    fn malformed_bootstrap_cannot_enter_the_v2_path() {
        assert_eq!(
            crate::RendezvousContext::decode_dropspot_payload(&[0; 24]),
            Err(crate::ProtocolError::UnsupportedVersion)
        );
    }

    #[test]
    fn dropspot_server_target_rejects_empty_identity_fields() {
        assert!(DropspotServerTarget::new("", "127.0.0.1:80").is_err());
        assert!(DropspotServerTarget::new("dropspot-00", "").is_err());
    }

    #[test]
    fn dropspot_config_requires_the_standard_endpoint_count() {
        let server = DropspotServerTarget::new("dropspot-00", "127.0.0.1:80").unwrap();
        assert!(DropspotCommunityConfig::new(vec![server]).is_err());
    }

    #[test]
    fn dropspot_config_rejects_duplicate_endpoint_identities() {
        let servers = (0..DROPSPOT_COMMUNITY_SIZE)
            .map(|_| DropspotServerTarget::new("dropspot-00", "127.0.0.1:80"))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(DropspotCommunityConfig::new(servers).is_err());
    }

    #[test]
    fn well_known_host_expands_one_origin_to_all_logical_endpoints() {
        let config =
            DropspotCommunityConfig::well_known_host_at("dropspots.example.test", 8080).unwrap();
        assert_eq!(config.servers.len(), DROPSPOT_COMMUNITY_SIZE);
        assert_eq!(config.servers[0].id, "dropspot-00");
        assert_eq!(config.servers[0].address, "dropspots.example.test:8080");
        assert_eq!(config.servers[15].id, "dropspot-15");
    }

    #[test]
    fn well_known_host_accepts_ipv4_and_bracketed_ipv6() {
        let ipv4 = DropspotCommunityConfig::well_known_host_at("127.0.0.1", 4646).unwrap();
        assert_eq!(ipv4.servers[0].address, "127.0.0.1:4646");
        let ipv6 = DropspotCommunityConfig::well_known_host_at("[2001:db8::1]", 4646).unwrap();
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
            assert!(
                DropspotCommunityConfig::well_known_host(host).is_err(),
                "{host}"
            );
        }
        assert!(DropspotCommunityConfig::well_known_host_at("dropspots.example.test", 0).is_err());
    }

    #[test]
    fn well_known_host_rejections_keep_typed_reasons() {
        let cases = [
            ("", DropspotCommunityConfigError::EmptyWellKnownHost),
            (
                "bad host",
                DropspotCommunityConfigError::WhitespaceInWellKnownHost,
            ),
            (
                "https://host",
                DropspotCommunityConfigError::SchemeInWellKnownHost,
            ),
            (
                "user@host",
                DropspotCommunityConfigError::UserinfoInWellKnownHost,
            ),
            (
                "host:8080",
                DropspotCommunityConfigError::PortInWellKnownHost,
            ),
            (
                "host/path",
                DropspotCommunityConfigError::PathInWellKnownHost,
            ),
            (
                "host?query",
                DropspotCommunityConfigError::QueryInWellKnownHost,
            ),
            (
                "host#fragment",
                DropspotCommunityConfigError::FragmentInWellKnownHost,
            ),
            (
                "host.",
                DropspotCommunityConfigError::TrailingDotInWellKnownHost,
            ),
            (
                "Host.test",
                DropspotCommunityConfigError::UppercaseInWellKnownHost,
            ),
        ];
        for (host, expected) in cases {
            let error = DropspotCommunityConfig::well_known_host(host)
                .err()
                .unwrap();
            assert_eq!(
                error.downcast_ref::<DropspotCommunityConfigError>(),
                Some(&expected),
                "{host}"
            );
        }
        let error = DropspotCommunityConfig::well_known_host_at("dropspots.example.test", 0)
            .err()
            .unwrap();
        assert_eq!(
            error.downcast_ref::<DropspotCommunityConfigError>(),
            Some(&DropspotCommunityConfigError::ZeroPort)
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
        provider::cancel_pending_reads(&mut tasks).await;
        assert!(tasks.is_empty());
    }
}
