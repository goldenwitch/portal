use std::{
    collections::{HashMap, HashSet},
    future::Future,
};

use super::*;
use futures::{future::BoxFuture, stream::FuturesUnordered, StreamExt};
use portal::quorum::{select_contiguous_block, ContiguousBlock, RoundCandidate};
use portal_board::BoardEndpointSnapshot;

pub struct BoardRendezvousProvider {
    transport: HttpBoardTransport,
    profile: BoardProfile,
    channel: PortalChannel,
    candidates: Vec<RoundCandidate>,
}

struct MultiFrontQueue<T> {
    fronts: FuturesUnordered<BoxFuture<'static, T>>,
}

impl<T> MultiFrontQueue<T> {
    fn new() -> Self {
        Self {
            fronts: FuturesUnordered::new(),
        }
    }

    fn push<F>(&mut self, front: F)
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.fronts.push(Box::pin(front));
    }

    async fn next(&mut self) -> Option<T> {
        self.fronts.next().await
    }

    fn is_empty(&self) -> bool {
        self.fronts.is_empty()
    }
}

struct EndpointReadQueue {
    transport: HttpBoardTransport,
    endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
    fronts: MultiFrontQueue<(
        BoardEndpoint,
        Result<Option<BoardEndpointSnapshot>, BoardRequestError>,
    )>,
}

impl EndpointReadQueue {
    fn new(
        transport: HttpBoardTransport,
        endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
    ) -> Self {
        let mut queue = Self {
            transport,
            endpoints,
            fronts: MultiFrontQueue::new(),
        };
        queue.enqueue_all(false);
        queue
    }

    fn enqueue_all(&mut self, delayed: bool) {
        for endpoint in self.endpoints {
            self.enqueue(endpoint, delayed);
        }
    }

    fn enqueue(&mut self, endpoint: BoardEndpoint, delayed: bool) {
        let transport = self.transport.clone();
        self.fronts.push(async move {
            if delayed {
                tokio::time::sleep(BOARD_ROUND_INTERVAL).await;
            }
            let result = transport
                .request_detailed(endpoint, None)
                .await
                .map(|response| response.snapshot);
            (endpoint, result)
        });
    }

    async fn next(
        &mut self,
    ) -> Option<(
        BoardEndpoint,
        Result<Option<BoardEndpointSnapshot>, BoardRequestError>,
    )> {
        self.fronts.next().await
    }

    fn is_empty(&self) -> bool {
        self.fronts.is_empty()
    }
}

impl BoardRendezvousProvider {
    pub fn from_config(config: &BoardConfig, channel: PortalChannel) -> Result<Self, BoardError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: BoardProfile::standard(),
            channel,
            candidates: Vec::new(),
        })
    }

    pub async fn publish_forever(
        &mut self,
        rendezvous: &RendezvousContext,
    ) -> Result<(), BoardError> {
        let redundant_payload = ProtocolPayload::new(rendezvous.encode_board_payload());
        let endpoints = *self.profile.endpoints();
        let channel = self
            .channel
            .clone()
            .with_random_generation()
            .map_err(|error| format!("board publish generation failed: {error}"))?;
        let window = self.channel.required_rounds() as u64;
        let mut first_round = 0u64;
        loop {
            let mut posts = MultiFrontQueue::new();
            for round in first_round..first_round.saturating_add(window) {
                let codec = channel.codec(round);
                for endpoint in endpoints {
                    let packet = codec
                        .encode(endpoint, &redundant_payload)
                        .map_err(|error| format!("board publish encode failed: {error}"))?;
                    let transport = self.transport.clone();
                    posts.push(async move {
                        let mut posted = false;
                        for source_address in transport.source_bindings() {
                            match timeout(
                                BOARD_REQUEST_TIMEOUT,
                                transport.post_from_source(endpoint, packet.clone(), source_address),
                            )
                            .await
                            {
                                Ok(Ok(())) => {
                                    posted = true;
                                }
                                Ok(Err(error)) => eprintln!(
                                    "endpoint board publish failed round={} endpoint={} source={:?}: {error}",
                                    round,
                                    endpoint.index(),
                                    source_address
                                ),
                                Err(_) => eprintln!(
                                    "endpoint board publish timed out round={} endpoint={} source={:?} after {}s",
                                    round,
                                    endpoint.index(),
                                    source_address,
                                    BOARD_REQUEST_TIMEOUT.as_secs()
                                ),
                            }
                        }
                        (round, endpoint, posted)
                    });
                }
            }
            let mut confirmations = HashMap::<u64, HashSet<usize>>::new();
            while let Some((round, endpoint, posted)) = posts.next().await {
                if posted {
                    confirmations
                        .entry(round)
                        .or_default()
                        .insert(endpoint.index());
                }
            }
            for round in first_round..first_round.saturating_add(window) {
                println!(
                    "endpoint board round {round} confirmations={}",
                    confirmations.get(&round).map_or(0, HashSet::len)
                );
            }
            first_round = first_round.saturating_add(window);
            tokio::time::sleep(BOARD_ROUND_INTERVAL).await;
        }
    }

    pub async fn resolve(&mut self) -> Result<RendezvousContext, BoardError> {
        let mut decryption = ContinuousDecryption::new(self.channel.required_rounds())
            .map_err(|error| format!("invalid board channel: {error}"))?;
        loop {
            if let Some(block) = self.read_round(&decryption).await? {
                println!(
                    "BOARD_READ_BLOCK generation={} round={}..{} assignments={}",
                    block.generation(),
                    block.start_round(),
                    block
                        .start_round()
                        .saturating_add(block.assignments().len() as u64 - 1),
                    block.assignments().len()
                );
                match RendezvousContext::decode_board_payload(block.payload().as_bytes()) {
                    Ok(rendezvous) => {
                        let accepted = block.assignments().iter().fold(false, |_, assignment| {
                            decryption.accept_generation_round(
                                block.generation(),
                                assignment.round,
                                true,
                            )
                        });
                        println!(
                            "BOARD_RESOLVE_GENERATION={} ROUND={}..{} authenticated=1 streak={} accepted={}",
                            block.generation(),
                            block.start_round(),
                            block.start_round().saturating_add(block.assignments().len() as u64 - 1),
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
                            block.start_round()
                        );
                        decryption.accept(false);
                        self.reset_read_progress();
                    }
                }
            }
            tokio::time::sleep(BOARD_ROUND_INTERVAL).await;
        }
    }

    async fn read_round(
        &mut self,
        decryption: &ContinuousDecryption,
    ) -> Result<Option<ContiguousBlock>, BoardError> {
        if let Some(block) = self.take_continuity_block(decryption) {
            return Ok(Some(block));
        }
        let channel = self.channel.clone();
        let codec = channel.codec(0);
        let mut reads = EndpointReadQueue::new(self.transport.clone(), *self.profile.endpoints());

        while let Some((endpoint, result)) = reads.next().await {
            let snapshot = match result {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    eprintln!("board read endpoint {} failed: {error:?}", endpoint.index());
                    reads.enqueue(endpoint, true);
                    continue;
                }
            };
            let Some(snapshot) = snapshot else {
                reads.enqueue(endpoint, true);
                continue;
            };
            let mut found_candidate = false;
            for slot in snapshot.slots() {
                let packet = BoardPacket::new(slot.packet().as_bytes().to_vec());
                let decoded = match codec.decode_with_generation(endpoint, &packet) {
                    Ok(decoded) => decoded,
                    Err(error) => {
                        eprintln!(
                            "board decode endpoint={} slot={} failed: {error}",
                            endpoint.index(),
                            slot.slot()
                        );
                        continue;
                    }
                };
                let Some((generation, packet_round, payload)) = decoded else {
                    continue;
                };
                found_candidate = true;
                self.candidates.push(RoundCandidate {
                    endpoint,
                    generation,
                    round: packet_round,
                    payload,
                });
            }
            if !found_candidate {
                reads.enqueue(endpoint, true);
            }

            if let Some(block) = self.take_continuity_block(decryption) {
                return Ok(Some(block));
            }

            if reads.is_empty() {
                reads.enqueue_all(false);
            }
        }
        Ok(None)
    }

    fn take_continuity_block(
        &mut self,
        decryption: &ContinuousDecryption,
    ) -> Option<ContiguousBlock> {
        let block = select_contiguous_block(
            &self.candidates,
            decryption.required_rounds(),
            decryption.last_generation_round(),
        )?;
        self.candidates.retain(|current| {
            !block.assignments().iter().any(|assignment| {
                current.generation == block.generation()
                    && current.round == assignment.round
                    && current.payload == *block.payload()
                    && current.endpoint == assignment.endpoint
            })
        });
        Some(block)
    }

    fn reset_read_progress(&mut self) {
        self.candidates.clear();
    }
}

#[cfg(test)]
pub(super) async fn cancel_pending_reads<T: 'static>(tasks: &mut JoinSet<T>) {
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

pub(super) fn transport_for_config(config: &BoardConfig) -> Result<HttpBoardTransport, BoardError> {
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

#[cfg(test)]
mod queue_tests {
    use std::time::Duration;

    use super::MultiFrontQueue;

    #[tokio::test]
    async fn ready_front_completes_while_another_front_is_pending() {
        let mut queue = MultiFrontQueue::new();
        queue.push(async { std::future::pending::<u8>().await });
        queue.push(async { 7u8 });

        let result = tokio::time::timeout(Duration::from_secs(1), queue.next())
            .await
            .expect("ready front should complete before pending front");
        assert_eq!(result, Some(7));
    }
}

#[derive(Clone)]
pub(super) struct HttpBoardTransport {
    servers: Vec<BoardServerTarget>,
    certificate_der: Option<Vec<u8>>,
    source_file: Option<PathBuf>,
}

#[derive(Debug)]
pub(super) struct BoardRequestResponse {
    pub(super) body: Option<Vec<u8>>,
    pub(super) snapshot: Option<BoardEndpointSnapshot>,
    pub(super) attempts: Vec<BoardAddressAttempt>,
}

#[derive(Debug)]
pub(super) struct BoardRequestError {
    pub(super) node: Box<BoardNodeIdentity>,
    pub(super) restriction: BoardNetworkRestriction,
    pub(super) attempts: Vec<BoardAddressAttempt>,
    pub(super) detail: String,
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

    pub(super) fn node(&self, endpoint: BoardEndpoint) -> Result<BoardNodeIdentity, BoardError> {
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

    pub(super) async fn request_detailed(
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
                            snapshot: response.snapshot.clone(),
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
                    crate::client_config(&rendezvous).map_err(|error| BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::QuicHandshake,
                        attempts: Vec::new(),
                        detail: error.to_string(),
                    })?,
                    rendezvous.server_name().to_owned(),
                )
            }
            None => (
                crate::public_client_config(&server.server_name).map_err(|error| {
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
                    crate::collect_client_body(&mut stream)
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
        let board_endpoint =
            portal_board::BoardEndpoint::from_index(endpoint.index()).ok_or_else(|| {
                BoardRequestError {
                    node: Box::new(node.clone()),
                    restriction: BoardNetworkRestriction::BoardResponse,
                    attempts: attempts.clone(),
                    detail: "board endpoint has no board-surface identity".to_owned(),
                }
            })?;
        let snapshot = response_body
            .as_deref()
            .map(|body| BoardEndpointSnapshot::decode(board_endpoint, body))
            .transpose()
            .map_err(|error| BoardRequestError {
                node: Box::new(node.clone()),
                restriction: BoardNetworkRestriction::BoardResponse,
                attempts: attempts.clone(),
                detail: error.to_string(),
            })?;
        Ok(BoardRequestResponse {
            body: response_body,
            snapshot,
            attempts,
        })
    }
}
