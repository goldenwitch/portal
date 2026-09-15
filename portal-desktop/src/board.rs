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

const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";
const BOARD_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const BOARD_ROUND_TIMEOUT: Duration = Duration::from_secs(15);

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

pub struct BoardRendezvousProvider {
    transport: HttpBoardTransport,
    profile: BoardProfile,
    channel: PortalChannel,
    redundancy_quorum: usize,
}

#[derive(Debug)]
struct PublishConfirmation {
    round: u64,
    endpoint: BoardEndpoint,
}

impl BoardRendezvousProvider {
    pub fn from_config(config: &BoardConfig, channel: PortalChannel) -> Result<Self, BoardError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: BoardProfile::standard(),
            channel,
            redundancy_quorum: config.redundancy_quorum,
        })
    }

    pub async fn publish_forever(
        &mut self,
        rendezvous: &RendezvousContext,
    ) -> Result<(), BoardError> {
        let redundant_payload = ProtocolPayload::new(rendezvous.encode_board_payload());
        let endpoints = *self.profile.endpoints();
        let mut round = 0u64;
        let mut head_workers = JoinSet::new();
        let channel = self
            .channel
            .clone()
            .with_random_generation()
            .map_err(|error| format!("board publish generation failed: {error}"))?;
        let mut head_senders = Vec::new();
        let (confirmation_sender, mut confirmation_receiver) = mpsc::unbounded_channel();
        for endpoint in endpoints {
            let (sender, mut receiver) = watch::channel::<Option<(u64, BoardPacket)>>(None);
            let transport = self.transport.clone();
            let confirmation_sender = confirmation_sender.clone();
            head_workers.spawn(async move {
                let mut posts = JoinSet::new();
                while receiver.changed().await.is_ok() {
                    let Some((round, packet)) = receiver.borrow_and_update().clone() else {
                        continue;
                    };
                    let source_bindings = transport.source_bindings();
                    if source_bindings.is_empty() {
                        eprintln!(
                            "endpoint board publish skipped endpoint={} reason=no-active-source",
                            endpoint.index()
                        );
                        continue;
                    }
                    for source_address in source_bindings {
                        let transport = transport.clone();
                        let confirmation_sender = confirmation_sender.clone();
                        let packet = packet.clone();
                        posts.spawn(async move {
                            match timeout(
                                BOARD_REQUEST_TIMEOUT,
                                transport.post_from_source(endpoint, packet, source_address),
                            )
                            .await
                            {
                                Ok(Ok(())) => {
                                    let _ = confirmation_sender.send(PublishConfirmation {
                                        round,
                                        endpoint,
                                    });
                                }
                                Ok(Err(error)) => eprintln!(
                                    "endpoint board publish head failed endpoint={} source={:?}: {error}",
                                    endpoint.index(),
                                    source_address
                                ),
                                Err(_) => eprintln!(
                                    "endpoint board publish head timed out endpoint={} source={:?} after {}s",
                                    endpoint.index(),
                                    source_address,
                                    BOARD_REQUEST_TIMEOUT.as_secs()
                                ),
                            }
                        });
                    }
                    while let Some(result) = posts.try_join_next() {
                        if let Err(error) = result {
                            eprintln!(
                                "endpoint board publish task failed endpoint={}: {error}",
                                endpoint.index()
                            );
                        }
                    }
                }
                posts.abort_all();
                while posts.join_next().await.is_some() {}
            });
            head_senders.push(sender);
        }

        loop {
            let codec = channel.codec(round);
            let mut dispatched = 0usize;
            let mut failed = 0usize;
            for (position, sender) in head_senders.iter().enumerate() {
                let endpoint = endpoints[position];
                let packet = codec
                    .encode(endpoint, &redundant_payload)
                    .map_err(|error| format!("board publish encode failed: {error}"))?;
                match sender.send(Some((round, packet))) {
                    Ok(()) => dispatched += 1,
                    Err(_) => failed += 1,
                }
            }
            println!("endpoint board round {round} dispatched heads={dispatched} failed={failed}");
            let mut confirmations = HashSet::new();
            let mut round_timed_out = false;
            while confirmations.len() < self.redundancy_quorum {
                let confirmation = match timeout(BOARD_ROUND_TIMEOUT, confirmation_receiver.recv())
                    .await
                {
                    Ok(Some(confirmation)) => confirmation,
                    Ok(None) => return Err("board publication confirmation stream closed".into()),
                    Err(_) => {
                        eprintln!(
                            "endpoint board round {round} quorum timed out after {}s confirmations={}",
                            BOARD_ROUND_TIMEOUT.as_secs(),
                            confirmations.len()
                        );
                        round_timed_out = true;
                        break;
                    }
                };
                if confirmation.round == round {
                    record_endpoint_confirmation(
                        &mut confirmations,
                        confirmation.endpoint,
                        self.redundancy_quorum,
                    );
                }
            }
            if round_timed_out {
                round = round.saturating_add(1);
                continue;
            }
            println!(
                "endpoint board round {round} quorum_confirmed={}",
                confirmations.len()
            );
            round = round.saturating_add(1);
            tokio::task::yield_now().await;
        }
    }

    pub async fn resolve(&mut self) -> Result<RendezvousContext, BoardError> {
        let mut decryption = ContinuousDecryption::new(self.channel.required_rounds())
            .map_err(|error| format!("invalid board channel: {error}"))?;
        loop {
            if let Some((generation, round, payload)) = self.read_round().await? {
                match RendezvousContext::decode_board_payload(payload.as_bytes()) {
                    Ok(rendezvous) => {
                        let accepted = decryption.accept_generation_round(generation, round, true);
                        println!(
                            "BOARD_RESOLVE_GENERATION={} ROUND={} authenticated=1 streak={} accepted={}",
                            generation,
                            round,
                            decryption.streak(),
                            accepted
                        );
                        if accepted {
                            return Ok(rendezvous);
                        }
                    }
                    Err(_) => {
                        eprintln!(
                            "BOARD_RESOLVE_ROUND={} authenticated=0 reason=payload-decode",
                            round
                        );
                        decryption.accept(false);
                    }
                }
            } else {
                decryption.accept(false);
            }
            tokio::task::yield_now().await;
        }
    }

    async fn read_round(&mut self) -> Result<Option<(u64, u64, ProtocolPayload)>, BoardError> {
        let channel = self.channel.clone();
        let codec = channel.codec(0);
        let mut read_tasks = JoinSet::new();
        let mut candidates = Vec::<(u64, u64, ProtocolPayload)>::new();
        let endpoints = *self.profile.endpoints();

        for endpoint in endpoints {
            let transport = self.transport.clone();
            read_tasks.spawn(async move {
                let result = transport
                    .request(endpoint, None)
                    .await
                    .map(|packet| packet.map(BoardPacket::new));
                (endpoint, result)
            });
        }

        while let Some(result) = read_tasks.join_next().await {
            let (endpoint, result) = result?;
            let packet = match result {
                Ok(packet) => packet,
                Err(error) => {
                    eprintln!("board read endpoint {} failed: {error:?}", endpoint.index());
                    continue;
                }
            };
            let Some(packet) = packet else {
                continue;
            };
            let decoded = match codec.decode_with_generation(endpoint, &packet) {
                Ok(decoded) => decoded,
                Err(error) => {
                    eprintln!("board decode endpoint {} failed: {error}", endpoint.index());
                    continue;
                }
            };
            let Some((generation, packet_round, decoded)) = decoded else {
                continue;
            };
            if let Some((generation, packet_round, payload)) = select_quorum_candidate(
                &mut candidates,
                (generation, packet_round, decoded),
                self.redundancy_quorum,
            ) {
                let confirmations = candidates
                    .iter()
                    .filter(|(candidate_generation, candidate_round, candidate)| {
                        *candidate_generation == generation
                            && *candidate_round == packet_round
                            && candidate == &payload
                    })
                    .count()
                    + 1;
                cancel_pending_reads(&mut read_tasks).await;
                println!(
                    "BOARD_READ_QUORUM generation={} round={} confirmations={}",
                    generation, packet_round, confirmations
                );
                return Ok(Some((generation, packet_round, payload)));
            }
        }

        Ok(None)
    }
}

fn record_endpoint_confirmation(
    confirmations: &mut HashSet<usize>,
    endpoint: BoardEndpoint,
    quorum: usize,
) -> bool {
    if quorum == 0 {
        return false;
    }
    confirmations.insert(endpoint.index());
    confirmations.len() >= quorum
}

fn select_quorum_candidate(
    candidates: &mut Vec<(u64, u64, ProtocolPayload)>,
    candidate: (u64, u64, ProtocolPayload),
    quorum: usize,
) -> Option<(u64, u64, ProtocolPayload)> {
    if quorum == 0 {
        return None;
    }
    let confirmations = candidates
        .iter()
        .filter(|(generation, round, payload)| {
            *generation == candidate.0 && *round == candidate.1 && payload == &candidate.2
        })
        .count()
        + 1;
    if confirmations >= quorum {
        Some(candidate)
    } else {
        candidates.push(candidate);
        None
    }
}

async fn cancel_pending_reads<T: 'static>(tasks: &mut JoinSet<T>) {
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

fn transport_for_config(config: &BoardConfig) -> Result<HttpBoardTransport, BoardError> {
    let certificate_der = config
        .certificate_path
        .as_ref()
        .map(std::fs::read)
        .transpose()?;
    Ok(HttpBoardTransport::new(
        config.servers.clone(),
        certificate_der,
    ))
}

fn server_port(address: &str) -> Result<u16, BoardError> {
    address
        .rsplit_once(':')
        .ok_or("board server address needs a port")?
        .1
        .parse()
        .map_err(|error| format!("invalid board server port: {error}").into())
}

#[derive(Clone)]
struct HttpBoardTransport {
    servers: Vec<BoardServerTarget>,
    certificate_der: Option<Vec<u8>>,
    source_file: Option<PathBuf>,
}

#[derive(Debug)]
struct BoardRequestResponse {
    body: Option<Vec<u8>>,
    attempts: Vec<BoardAddressAttempt>,
}

#[derive(Debug)]
struct BoardRequestError {
    node: Box<BoardNodeIdentity>,
    restriction: BoardNetworkRestriction,
    attempts: Vec<BoardAddressAttempt>,
    detail: String,
}

impl std::fmt::Display for BoardRequestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "node {} endpoint {} ({} @ {}) restriction {}: {}; attempts={:?}",
            self.node.id,
            self.node.endpoint,
            self.node.server_name,
            self.node.address,
            self.restriction,
            self.detail,
            self.attempts
        )
    }
}

impl std::error::Error for BoardRequestError {}

fn address_family(address: SocketAddr) -> BoardAddressFamily {
    if address.is_ipv4() {
        BoardAddressFamily::Ipv4
    } else {
        BoardAddressFamily::Ipv6
    }
}

fn restriction_for_attempts(attempts: &[BoardAddressAttempt]) -> BoardNetworkRestriction {
    if attempts
        .iter()
        .any(|attempt| matches!(attempt.outcome, BoardAddressOutcome::TimedOut))
    {
        BoardNetworkRestriction::UdpTimeout
    } else if !attempts.is_empty()
        && attempts.iter().all(|attempt| {
            attempt.family == BoardAddressFamily::Ipv6
                && matches!(attempt.outcome, BoardAddressOutcome::InvalidRemoteAddress)
        })
    {
        BoardNetworkRestriction::Ipv6Unavailable
    } else {
        BoardNetworkRestriction::QuicHandshake
    }
}

impl HttpBoardTransport {
    fn new(servers: Vec<BoardServerTarget>, certificate_der: Option<Vec<u8>>) -> Self {
        Self {
            servers,
            certificate_der,
            source_file: std::env::var_os("PORTAL_BOARD_SOURCE_FILE").map(PathBuf::from),
        }
    }

    fn node(&self, endpoint: BoardEndpoint) -> Result<BoardNodeIdentity, BoardError> {
        let server = self
            .servers
            .get(endpoint.index())
            .ok_or("board endpoint has no known server")?;
        Ok(BoardNodeIdentity {
            endpoint: endpoint.index(),
            id: server.id.clone(),
            address: server.address.clone(),
            server_name: server.server_name.clone(),
        })
    }

    async fn request(
        &self,
        endpoint: BoardEndpoint,
        body: Option<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>, BoardError> {
        self.request_detailed(endpoint, body)
            .await
            .map(|response| response.body)
            .map_err(|error| Box::new(error) as BoardError)
    }

    async fn post_from_source(
        &self,
        endpoint: BoardEndpoint,
        packet: BoardPacket,
        source_address: Option<SocketAddr>,
    ) -> Result<(), BoardError> {
        self.request_detailed_once(endpoint, Some(packet.as_bytes().to_vec()), source_address)
            .await
            .map(|_| ())
            .map_err(|error| Box::new(error) as BoardError)
    }

    fn source_bindings(&self) -> Vec<Option<SocketAddr>> {
        let Some(path) = &self.source_file else {
            return vec![None];
        };
        std::fs::read_to_string(path)
            .map(|contents| parse_source_bindings(&contents))
            .unwrap_or_default()
    }

    async fn request_detailed(
        &self,
        endpoint: BoardEndpoint,
        body: Option<Vec<u8>>,
    ) -> Result<BoardRequestResponse, BoardRequestError> {
        let bindings = self.source_bindings();
        let fanout = body.is_some();
        if self.source_file.is_some() {
            eprintln!(
                "board source fanout endpoint={} sources={} operation={}",
                endpoint.index(),
                bindings.len(),
                if fanout { "post" } else { "read" }
            );
        }
        let mut first_response = None;
        let mut first_error = None;
        let mut additional_errors = Vec::new();
        for source_address in bindings {
            match self
                .request_detailed_once(endpoint, body.clone(), source_address)
                .await
            {
                Ok(response) => {
                    if first_response.is_none() {
                        first_response = Some(BoardRequestResponse {
                            body: response.body.clone(),
                            attempts: response.attempts.clone(),
                        });
                    }
                    if !fanout {
                        return Ok(response);
                    }
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    } else {
                        additional_errors.push(error.to_string());
                    }
                }
            }
        }
        if fanout {
            if let Some(error) = first_error {
                let detail = if additional_errors.is_empty() {
                    error.detail.clone()
                } else {
                    format!(
                        "{}; additional source failures: {}",
                        error.detail,
                        additional_errors.join("; ")
                    )
                };
                return Err(BoardRequestError { detail, ..error });
            }
        } else if let Some(error) = first_error {
            return Err(error);
        }
        first_response.ok_or_else(|| BoardRequestError {
            node: Box::new(self.node(endpoint).unwrap_or(BoardNodeIdentity {
                endpoint: endpoint.index(),
                id: format!("board-{index:02}", index = endpoint.index()),
                address: String::new(),
                server_name: String::new(),
            })),
            restriction: BoardNetworkRestriction::BoardResponse,
            attempts: Vec::new(),
            detail: "board source fanout produced no response".to_owned(),
        })
    }

    async fn request_detailed_once(
        &self,
        endpoint: BoardEndpoint,
        body: Option<Vec<u8>>,
        source_address: Option<SocketAddr>,
    ) -> Result<BoardRequestResponse, BoardRequestError> {
        let node = self.node(endpoint).map_err(|error| BoardRequestError {
            node: Box::new(BoardNodeIdentity {
                endpoint: endpoint.index(),
                id: format!("board-{index:02}", index = endpoint.index()),
                address: String::new(),
                server_name: String::new(),
            }),
            restriction: BoardNetworkRestriction::BoardResponse,
            attempts: Vec::new(),
            detail: error.to_string(),
        })?;
        let server = self
            .servers
            .get(endpoint.index())
            .expect("node lookup validated the board endpoint");
        let (client_config, server_name) = match &self.certificate_der {
            Some(certificate_der) => {
                let rendezvous = RendezvousContext::new(
                    server.address.clone(),
                    server.server_name.clone(),
                    certificate_der.clone(),
                )
                .map_err(|error| BoardRequestError {
                    node: Box::new(node.clone()),
                    restriction: BoardNetworkRestriction::QuicHandshake,
                    attempts: Vec::new(),
                    detail: error.to_string(),
                })?;
                (
                    super::client_config(&rendezvous).map_err(|error| BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::QuicHandshake,
                        attempts: Vec::new(),
                        detail: error.to_string(),
                    })?,
                    rendezvous.server_name().to_owned(),
                )
            }
            None => (
                super::public_client_config(&server.server_name).map_err(|error| {
                    BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::QuicHandshake,
                        attempts: Vec::new(),
                        detail: error.to_string(),
                    }
                })?,
                server.server_name.clone(),
            ),
        };
        let mut addresses = match timeout(
            BOARD_REQUEST_TIMEOUT,
            tokio::net::lookup_host(&server.address),
        )
        .await
        {
            Ok(result) => result
                .map_err(|error| BoardRequestError {
                    node: Box::new(node.clone()),
                    restriction: BoardNetworkRestriction::DnsResolution,
                    attempts: Vec::new(),
                    detail: error.to_string(),
                })?
                .collect::<Vec<_>>(),
            Err(_) => {
                return Err(BoardRequestError {
                    node: Box::new(node.clone()),
                    restriction: BoardNetworkRestriction::DnsResolution,
                    attempts: Vec::new(),
                    detail: format!(
                        "board DNS lookup timed out after {}s",
                        BOARD_REQUEST_TIMEOUT.as_secs()
                    ),
                })
            }
        };
        if addresses.is_empty() {
            return Err(BoardRequestError {
                node: Box::new(node.clone()),
                restriction: BoardNetworkRestriction::DnsResolution,
                attempts: Vec::new(),
                detail: "board server address did not resolve".to_owned(),
            });
        }
        addresses.sort_by_key(|address| if address.is_ipv4() { 0 } else { 1 });
        let mut attempts = Vec::new();
        let mut connection_errors = Vec::new();
        let (endpoint_handle, connection) = 'connect: {
            for address in addresses {
                let started = Instant::now();
                let family = address_family(address);
                let local_address = match source_address {
                    Some(source) if address_family(source) != family => continue,
                    Some(source) => source,
                    None => match family {
                        BoardAddressFamily::Ipv4 => SocketAddr::from(([0, 0, 0, 0], 0)),
                        BoardAddressFamily::Ipv6 => SocketAddr::from(([0; 8], 0)),
                    },
                };
                let mut endpoint_handle = match quinn::Endpoint::client(local_address) {
                    Ok(endpoint_handle) => endpoint_handle,
                    Err(error) => {
                        let error = error.to_string();
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::LocalBindFailed {
                                error: error.clone(),
                            },
                        });
                        connection_errors.push(format!(
                            "{address}: local {local_address} bind failed: {error}"
                        ));
                        continue;
                    }
                };
                endpoint_handle.set_default_client_config(client_config.clone());
                let connecting = match endpoint_handle.connect(address, &server_name) {
                    Ok(connecting) => connecting,
                    Err(error) => {
                        let error = format!("{error:?}");
                        let outcome = if error.contains("InvalidRemoteAddress") {
                            BoardAddressOutcome::InvalidRemoteAddress
                        } else {
                            BoardAddressOutcome::Failed {
                                error: error.clone(),
                            }
                        };
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome,
                        });
                        connection_errors.push(format!("{address}: {error}"));
                        continue;
                    }
                };
                match timeout(BOARD_REQUEST_TIMEOUT, connecting).await {
                    Ok(Ok(connection)) => {
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::Connected,
                        });
                        break 'connect (endpoint_handle, connection);
                    }
                    Ok(Err(error)) => {
                        let error = format!("{error:?}");
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::Failed {
                                error: error.clone(),
                            },
                        });
                        connection_errors.push(format!("{address}: {error}"));
                    }
                    Err(_) => {
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::TimedOut,
                        });
                        connection_errors.push(format!(
                            "{address}: QUIC connect timed out after {}s",
                            BOARD_REQUEST_TIMEOUT.as_secs()
                        ));
                    }
                }
            }
            return Err(BoardRequestError {
                node: Box::new(node.clone()),
                restriction: restriction_for_attempts(&attempts),
                attempts,
                detail: format!(
                    "board QUIC connect failed: {}",
                    connection_errors.join("; ")
                ),
            });
        };
        let h3_connection = h3_quinn::Connection::new(connection.clone());
        let (mut driver, mut send_request) =
            match timeout(BOARD_REQUEST_TIMEOUT, h3::client::new(h3_connection)).await {
                Ok(result) => result.map_err(|error| BoardRequestError {
                    node: Box::new(node.clone()),
                    restriction: BoardNetworkRestriction::Http3,
                    attempts: attempts.clone(),
                    detail: format!("board HTTP/3 setup failed: {error:?}"),
                })?,
                Err(_) => {
                    return Err(BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::Http3,
                        attempts: attempts.clone(),
                        detail: format!(
                            "board HTTP/3 setup timed out after {}s",
                            BOARD_REQUEST_TIMEOUT.as_secs()
                        ),
                    })
                }
            };
        let operation = if body.is_some() { "post" } else { "read" };
        let port = server_port(&server.address).map_err(|error| BoardRequestError {
            node: Box::new(node.clone()),
            restriction: BoardNetworkRestriction::BoardResponse,
            attempts: attempts.clone(),
            detail: error.to_string(),
        })?;
        let path = format!(
            "https://{}:{}/board/v1/endpoint/{}/{}",
            server.server_name,
            port,
            endpoint.index(),
            operation,
        );

        let drive = async move {
            Err::<(), ConnectionError>(
                std::future::poll_fn(|context| driver.poll_close(context)).await,
            )
        };
        let request_has_body = body.is_some();
        let request = async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(())?;
            let mut stream = send_request
                .send_request(request)
                .await
                .map_err(|error| format!("board request open failed: {error:?}"))?;
            if let Some(body) = body {
                stream
                    .send_data(Bytes::from(body))
                    .await
                    .map_err(|error| format!("board request body failed: {error:?}"))?;
            }
            match stream.finish().await {
                Ok(()) => {}
                Err(StreamError::RemoteTerminate { code, .. })
                    if !request_has_body
                        && (code == h3::error::Code::H3_NO_ERROR || code.value() == 0) => {}
                Err(error) => return Err(format!("board request finish failed: {error:?}").into()),
            }
            let response = stream
                .recv_response()
                .await
                .map_err(|error| format!("board response headers failed: {error:?}"))?;
            let response_body = match response.status() {
                StatusCode::OK => Some(
                    super::collect_client_body(&mut stream)
                        .await
                        .map_err(|error| format!("board response body failed: {error:?}"))?,
                ),
                StatusCode::NO_CONTENT => None,
                status => return Err(format!("board endpoint returned {status}").into()),
            };
            Ok::<_, BoardError>(response_body)
        };

        let drive_handle = tokio::spawn(drive);
        let response_body = match timeout(BOARD_REQUEST_TIMEOUT, request).await {
            Ok(Ok(response_body)) => response_body,
            Ok(Err(error)) => {
                connection.close(quinn::VarInt::from_u32(0), b"board request failed");
                drive_handle.abort();
                let detail = error.to_string();
                let restriction = if detail.starts_with("board endpoint returned") {
                    BoardNetworkRestriction::BoardResponse
                } else {
                    BoardNetworkRestriction::Http3
                };
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction,
                    attempts,
                    detail,
                });
            }
            Err(_) => {
                connection.close(quinn::VarInt::from_u32(0), b"board request timeout");
                drive_handle.abort();
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::Http3,
                    attempts,
                    detail: format!(
                        "board HTTP/3 request timed out after {}s",
                        BOARD_REQUEST_TIMEOUT.as_secs()
                    ),
                });
            }
        };
        connection.close(quinn::VarInt::from_u32(0), b"board request complete");
        drive_handle.abort();
        let _ = timeout(BOARD_REQUEST_TIMEOUT, endpoint_handle.wait_idle()).await;
        Ok(BoardRequestResponse {
            body: response_body,
            attempts,
        })
    }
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
            select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            None
        );
        assert_eq!(
            select_quorum_candidate(
                &mut candidates,
                (7, 4, ProtocolPayload::new(b"conflict".to_vec())),
                3,
            ),
            None
        );
        assert_eq!(
            select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            None
        );
        assert_eq!(
            select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            Some((7, 4, payload))
        );
    }

    #[test]
    fn quorum_does_not_accept_loss_or_a_mismatched_round() {
        let mut candidates = Vec::new();
        let payload = ProtocolPayload::new(b"rendezvous".to_vec());

        assert_eq!(
            select_quorum_candidate(&mut candidates, (7, 4, payload.clone()), 3),
            None
        );
        assert_eq!(
            select_quorum_candidate(&mut candidates, (7, 5, payload), 3),
            None
        );
        assert_eq!(candidates.len(), 2);
    }

    #[test]
    fn publication_quorum_counts_distinct_endpoints_not_source_heads() {
        let mut confirmations = HashSet::new();
        let profile = BoardProfile::standard();
        let endpoint = profile.endpoint(0).unwrap();

        assert!(!record_endpoint_confirmation(
            &mut confirmations,
            endpoint,
            3
        ));
        assert!(!record_endpoint_confirmation(
            &mut confirmations,
            endpoint,
            3
        ));
        assert!(!record_endpoint_confirmation(
            &mut confirmations,
            profile.endpoint(1).unwrap(),
            3
        ));
        assert!(record_endpoint_confirmation(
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
        cancel_pending_reads(&mut tasks).await;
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
