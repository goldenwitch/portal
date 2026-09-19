use std::{future::Future, net::SocketAddr, panic::AssertUnwindSafe, path::PathBuf, sync::Arc};

use super::board_wire::decode_snapshot;
use super::*;
use crate::{
    quorum::{ContiguousBlock, QuorumAccumulator},
    BoardEndpointSnapshot, ChannelGrant, DiscoveredRendezvous, PortalChannelCodec,
    PortalTrustProfile, RendezvousContext,
};
use bytes::Bytes;
use futures::{
    future::{BoxFuture, FutureExt},
    stream::FuturesUnordered,
    StreamExt,
};
use http::{header::CONTENT_TYPE, Method, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper::Request;
use hyper_util::rt::TokioIo;
use tokio::net::TcpSocket;

pub struct BoardRendezvousProvider {
    transport: HttpBoardTransport,
    profile: BoardProfile,
    publications: PublicationTaskSet,
    read_delay: ReadDelay,
}

struct MultiFrontQueue<T> {
    fronts: FuturesUnordered<BoxFuture<'static, T>>,
}

type ReadDelay = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

fn default_read_delay() -> ReadDelay {
    Arc::new(|| -> BoxFuture<'static, ()> { Box::pin(tokio::time::sleep(BOARD_ROUND_INTERVAL)) })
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
}

#[derive(Debug)]
struct PublicationOutcome {
    round: u64,
    endpoint: BoardEndpoint,
    posted: bool,
}

struct PublicationTaskSet {}

impl PublicationTaskSet {
    const fn new() -> Self {
        Self {}
    }

    fn dispatch<I, F>(&mut self, tasks: I)
    where
        I: IntoIterator<Item = F>,
        F: Future<Output = PublicationOutcome> + Send + 'static,
    {
        for task in tasks {
            tokio::spawn(async move {
                match AssertUnwindSafe(task).catch_unwind().await {
                    Ok(outcome) => println!(
                        "endpoint board round={} endpoint={} posted={}",
                        outcome.round,
                        outcome.endpoint.index(),
                        outcome.posted
                    ),
                    Err(_) => eprintln!("endpoint board publication task panicked"),
                }
            });
        }
    }
}

struct EndpointReadQueue {
    transport: HttpBoardTransport,
    endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
    read_delay: ReadDelay,
    fronts: MultiFrontQueue<(
        BoardEndpoint,
        Result<Option<BoardEndpointSnapshot>, BoardRequestError>,
    )>,
}

impl EndpointReadQueue {
    fn new(
        transport: HttpBoardTransport,
        endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
        read_delay: ReadDelay,
    ) -> Self {
        let mut queue = Self {
            transport,
            endpoints,
            read_delay,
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
        let read_delay = self.read_delay.clone();
        self.fronts.push(async move {
            if delayed {
                read_delay().await;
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
}

impl BoardRendezvousProvider {
    pub fn from_config(config: &BoardConfig) -> Result<Self, BoardError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: BoardProfile::standard(),
            publications: PublicationTaskSet::new(),
            read_delay: default_read_delay(),
        })
    }

    pub async fn publish_forever(
        &mut self,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        channel: &PortalChannel,
        rendezvous: &RendezvousContext,
    ) -> Result<(), BoardError> {
        let redundant_payload = ProtocolPayload::new(rendezvous.encode_board_payload());
        let endpoints = *self.profile.endpoints();
        let publication_channel = channel
            .clone()
            .with_random_generation()
            .map_err(|error| format!("board publish generation failed: {error}"))?;
        let window = channel.required_rounds() as u64;
        let mut first_round = 0u64;
        loop {
            self.publish_window(
                &profile,
                &grant,
                &publication_channel,
                &redundant_payload,
                endpoints,
                first_round,
            )
            .await?;
            first_round = first_round.saturating_add(window);
            tokio::time::sleep(BOARD_ROUND_INTERVAL).await;
        }
    }

    pub async fn publish_once(
        &mut self,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        channel: &PortalChannel,
        rendezvous: &RendezvousContext,
    ) -> Result<(), BoardError> {
        let redundant_payload = ProtocolPayload::new(rendezvous.encode_board_payload());
        let publication_channel = channel
            .clone()
            .with_random_generation()
            .map_err(|error| format!("board publish generation failed: {error}"))?;
        self.publish_window(
            &profile,
            &grant,
            &publication_channel,
            &redundant_payload,
            *self.profile.endpoints(),
            0,
        )
        .await
    }

    async fn publish_window(
        &mut self,
        profile: &Arc<PortalTrustProfile>,
        grant: &ChannelGrant,
        channel: &PortalChannel,
        payload: &ProtocolPayload,
        endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
        first_round: u64,
    ) -> Result<(), BoardError> {
        let window = channel.required_rounds() as u64;
        let mut posts = Vec::with_capacity(window as usize * endpoints.len());
        for round in first_round..first_round.saturating_add(window) {
            for endpoint in endpoints {
                let rendezvous = RendezvousContext::decode_board_payload(payload.as_bytes())
                    .map_err(|_| "board publish bootstrap is invalid")?;
                let codec = PortalChannelCodec::for_endpoint(profile.clone(), grant.clone())
                    .map_err(|error| format!("board publish codec failed: {error}"))?;
                let packet = codec
                    .seal(endpoint, channel.generation(), round, &rendezvous)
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
                    PublicationOutcome {
                        round,
                        endpoint,
                        posted,
                    }
                });
            }
        }
        self.publications.dispatch(posts);
        Ok(())
    }

    pub async fn resolve(
        &mut self,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        channel: &PortalChannel,
    ) -> Result<DiscoveredRendezvous, BoardError> {
        let peer_policy = profile
            .peer_policy_by_identity_digest(grant.endpoint_identity_digest())
            .map_err(|error| format!("board discovery peer policy failed: {error}"))?
            .clone();
        let codec = PortalChannelCodec::for_operator(profile, grant, peer_policy.clone())
            .map_err(|error| format!("board discovery codec failed: {error}"))?;
        let mut quorum = QuorumAccumulator::new(channel.clone(), codec)?;
        loop {
            if let Some(block) = self.read_round(&mut quorum).await? {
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
                        let accepted = quorum.commit(&block);
                        println!(
                            "BOARD_RESOLVE_GENERATION={} ROUND={}..{} authenticated=1 streak={} accepted={}",
                            block.generation(),
                            block.start_round(),
                            block.start_round().saturating_add(block.assignments().len() as u64 - 1),
                            quorum.decryption().streak(),
                            accepted
                        );
                        if accepted {
                            return Ok(DiscoveredRendezvous::new(
                                rendezvous,
                                block.generation(),
                                block.start_round(),
                                peer_policy.clone(),
                            ));
                        }
                    }
                    Err(_) => {
                        eprintln!(
                            "BOARD_RESOLVE_ROUND={} authenticated=0 reason=payload-decode",
                            block.start_round()
                        );
                        quorum.reject();
                    }
                }
            }
            tokio::time::sleep(BOARD_ROUND_INTERVAL).await;
        }
    }

    async fn read_round(
        &mut self,
        quorum: &mut QuorumAccumulator,
    ) -> Result<Option<ContiguousBlock>, BoardError> {
        let mut reads = EndpointReadQueue::new(
            self.transport.clone(),
            *self.profile.endpoints(),
            self.read_delay.clone(),
        );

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
            let observation = quorum.inspect_snapshot(
                endpoint,
                snapshot
                    .slots()
                    .iter()
                    .map(|slot| BoardPacket::new(slot.packet().as_bytes().to_vec())),
            );
            let observation = observation.map_err(|error| -> BoardError { Box::new(error) })?;
            if let Some(block) = observation.into_block() {
                return Ok(Some(block));
            }
            reads.enqueue(endpoint, true);
        }
        Ok(None)
    }
}

impl crate::PeerDiscovery for BoardRendezvousProvider {
    type Error = BoardDiscoveryError;

    fn announce<'a>(
        &'a mut self,
        profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
        rendezvous: &'a RendezvousContext,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async move {
            self.publish_once(profile, grant.clone(), channel, rendezvous)
                .await
                .map_err(BoardDiscoveryError)
        })
    }

    fn discover<'a>(
        &'a mut self,
        profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
    ) -> BoxFuture<'a, Result<DiscoveredRendezvous, Self::Error>> {
        Box::pin(async move {
            self.resolve(profile, grant.clone(), channel)
                .await
                .map_err(BoardDiscoveryError)
        })
    }
}

#[cfg(test)]
pub(super) async fn cancel_pending_reads<T: 'static>(tasks: &mut JoinSet<T>) {
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

pub(super) fn transport_for_config(config: &BoardConfig) -> Result<HttpBoardTransport, BoardError> {
    Ok(HttpBoardTransport::new(config.servers.clone()))
}

#[cfg(test)]
mod queue_tests {
    use super::MultiFrontQueue;

    #[tokio::test]
    async fn ready_front_completes_while_another_front_is_pending() {
        let mut queue = MultiFrontQueue::new();
        queue.push(async { std::future::pending::<u8>().await });
        queue.push(async { 7u8 });

        let result = queue.next().await;
        assert_eq!(result, Some(7));
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use crate::{
        mint::{mint_portal, mint_root},
        BoardSlotRecord, ChannelGrant, OperatorPolicy, PeerPolicy, PortalTrustProfile, SystemClock,
        PORTAL_CHANNEL_KEY_LENGTH,
    };
    use bytes::Bytes;
    use http::{header::CONTENT_TYPE, Method, Response, StatusCode};
    use http_body_util::Full;
    use hyper::{
        body::Incoming, server::conn::http1 as server_http1, service::service_fn, Request,
    };
    use hyper_util::rt::TokioIo;
    use std::{collections::HashSet, convert::Infallible, time::Duration};
    use tokio::{
        net::TcpListener,
        sync::{mpsc, watch, Mutex, Semaphore},
        task::JoinHandle,
        time::timeout,
    };

    #[derive(Clone, Copy)]
    enum FixtureScenario {
        EmptyEndpoint,
        FailedEndpoint,
        PendingAfterFirst,
    }

    struct FixtureState {
        channel: PortalChannel,
        rendezvous: RendezvousContext,
        profile: std::sync::Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        scenario: FixtureScenario,
        attempts: Mutex<[usize; BOARD_ENDPOINT_COUNT]>,
        initial_requests: mpsc::UnboundedSender<usize>,
        refresh_requests: mpsc::UnboundedSender<usize>,
        refresh_release: watch::Receiver<bool>,
        winner_release: watch::Receiver<bool>,
        cancellations: mpsc::UnboundedSender<usize>,
    }

    struct PendingReadGuard {
        endpoint: usize,
        cancellations: mpsc::UnboundedSender<usize>,
    }

    impl Drop for PendingReadGuard {
        fn drop(&mut self) {
            let _ = self.cancellations.send(self.endpoint);
        }
    }

    struct ReadFixture {
        config: BoardConfig,
        channel: PortalChannel,
        profile: std::sync::Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        initial_requests: mpsc::UnboundedReceiver<usize>,
        refresh_requests: mpsc::UnboundedReceiver<usize>,
        cancellations: mpsc::UnboundedReceiver<usize>,
        refresh_release: watch::Sender<bool>,
        winner_release: watch::Sender<bool>,
        server: JoinHandle<()>,
    }

    impl Drop for ReadFixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    async fn start_fixture(scenario: FixtureScenario) -> ReadFixture {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = BoardConfig::well_known_host_at("127.0.0.1", address.port()).unwrap();
        let channel = PortalChannel::new(
            "rendezvous-refresh-test",
            "portal.rendezvous.refresh.test",
            [0x5a; PORTAL_CHANNEL_KEY_LENGTH],
            2,
        )
        .unwrap()
        .with_generation(1);
        let rendezvous =
            RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x44; 32])
                .unwrap();
        let root = mint_root().unwrap();
        let endpoint = mint_portal(&root).unwrap();
        let operator = mint_portal(&root).unwrap();
        let grant = ChannelGrant::new(
            channel.id(),
            channel.domain(),
            [0x5a; PORTAL_CHANNEL_KEY_LENGTH],
            2,
            operator.identity_certificate_digest(),
            endpoint.identity_certificate_digest(),
        )
        .unwrap();
        let selector = grant.selector_for_policy();
        let peer = PeerPolicy::new(
            "endpoint.test",
            endpoint.identity_certificate_digest(),
            endpoint.discovery_encryption_public_key(),
            endpoint.discovery_verification_public_key(),
            vec![selector.clone()],
        )
        .unwrap();
        let operator_policy = OperatorPolicy::new(
            operator.identity_certificate_digest(),
            "operator.test",
            operator.discovery_encryption_public_key(),
            operator.discovery_verification_public_key(),
            vec![selector],
        )
        .unwrap();
        let profile = endpoint
            .profile_builder("endpoint.test")
            .unwrap()
            .clock(std::sync::Arc::new(SystemClock))
            .peer_policy(peer)
            .operator_policy(operator_policy)
            .channel_grant(grant.clone())
            .build()
            .unwrap();
        let operator_profile = operator
            .profile_builder("operator.test")
            .unwrap()
            .clock(std::sync::Arc::new(SystemClock))
            .peer_policy(
                PeerPolicy::new(
                    "endpoint.test",
                    endpoint.identity_certificate_digest(),
                    endpoint.discovery_encryption_public_key(),
                    endpoint.discovery_verification_public_key(),
                    vec![grant.selector_for_policy()],
                )
                .unwrap(),
            )
            .operator_policy(
                OperatorPolicy::new(
                    operator.identity_certificate_digest(),
                    "operator.test",
                    operator.discovery_encryption_public_key(),
                    operator.discovery_verification_public_key(),
                    vec![grant.selector_for_policy()],
                )
                .unwrap(),
            )
            .channel_grant(grant.clone())
            .build()
            .unwrap();
        let (initial_sender, initial_requests) = mpsc::unbounded_channel();
        let (refresh_sender, refresh_requests) = mpsc::unbounded_channel();
        let (cancellation_sender, cancellations) = mpsc::unbounded_channel();
        let (refresh_release, refresh_receiver) = watch::channel(false);
        let (winner_release, winner_receiver) = watch::channel(false);
        let state = std::sync::Arc::new(FixtureState {
            channel: channel.clone(),
            rendezvous,
            profile,
            grant,
            scenario,
            attempts: Mutex::new([0; BOARD_ENDPOINT_COUNT]),
            initial_requests: initial_sender,
            refresh_requests: refresh_sender,
            refresh_release: refresh_receiver,
            winner_release: winner_receiver,
            cancellations: cancellation_sender,
        });
        let fixture_grant = state.grant.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let state = state.clone();
                tokio::spawn(async move {
                    let service =
                        service_fn(move |request| handle_fixture_request(request, state.clone()));
                    let _ = server_http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        ReadFixture {
            config,
            channel,
            profile: operator_profile,
            grant: fixture_grant,
            initial_requests,
            refresh_requests,
            cancellations,
            refresh_release,
            winner_release,
            server,
        }
    }

    async fn handle_fixture_request(
        request: Request<Incoming>,
        state: std::sync::Arc<FixtureState>,
    ) -> Result<Response<Full<Bytes>>, Infallible> {
        if request.method() != Method::POST {
            return Ok(fixture_response(StatusCode::METHOD_NOT_ALLOWED, None));
        }
        let Some(suffix) = request.uri().path().strip_prefix("/board/v1/endpoint/") else {
            return Ok(fixture_response(StatusCode::BAD_REQUEST, None));
        };
        let Some((index_text, operation)) = suffix.split_once('/') else {
            return Ok(fixture_response(StatusCode::BAD_REQUEST, None));
        };
        let Ok(endpoint_index) = index_text.parse::<usize>() else {
            return Ok(fixture_response(StatusCode::BAD_REQUEST, None));
        };
        if endpoint_index >= BOARD_ENDPOINT_COUNT || operation != "read" {
            return Ok(fixture_response(StatusCode::BAD_REQUEST, None));
        }
        let attempt = {
            let mut attempts = state.attempts.lock().await;
            let attempt = attempts[endpoint_index];
            attempts[endpoint_index] += 1;
            attempt
        };
        if attempt == 0 {
            let _ = state.initial_requests.send(endpoint_index);
        } else {
            let _ = state.refresh_requests.send(endpoint_index);
        }

        if endpoint_index == BOARD_ENDPOINT_COUNT - 1 {
            let status = match state.scenario {
                FixtureScenario::FailedEndpoint => StatusCode::SERVICE_UNAVAILABLE,
                FixtureScenario::EmptyEndpoint | FixtureScenario::PendingAfterFirst => {
                    StatusCode::NO_CONTENT
                }
            };
            return Ok(fixture_response(status, None));
        }
        if attempt == 0 {
            return Ok(fixture_snapshot_response(&state, endpoint_index, 0));
        }

        if matches!(state.scenario, FixtureScenario::PendingAfterFirst) && endpoint_index != 0 {
            let _guard = PendingReadGuard {
                endpoint: endpoint_index,
                cancellations: state.cancellations.clone(),
            };
            std::future::pending::<()>().await;
            return Ok(fixture_response(StatusCode::INTERNAL_SERVER_ERROR, None));
        }
        let mut release = match state.scenario {
            FixtureScenario::PendingAfterFirst if endpoint_index == 0 => {
                state.winner_release.clone()
            }
            FixtureScenario::EmptyEndpoint
            | FixtureScenario::FailedEndpoint
            | FixtureScenario::PendingAfterFirst => state.refresh_release.clone(),
        };
        while !*release.borrow() {
            release.changed().await.unwrap();
        }
        Ok(fixture_snapshot_response(&state, endpoint_index, 1))
    }

    fn fixture_snapshot_response(
        state: &FixtureState,
        endpoint_index: usize,
        round: u64,
    ) -> Response<Full<Bytes>> {
        let endpoint = BoardEndpoint::from_index(endpoint_index).unwrap();
        let packet = PortalChannelCodec::for_endpoint(state.profile.clone(), state.grant.clone())
            .unwrap()
            .seal(
                endpoint,
                state.channel.generation(),
                round,
                &state.rendezvous,
            )
            .unwrap();
        let slot = BoardSlotRecord::new(0, round + 1, packet).unwrap();
        let snapshot = BoardEndpointSnapshot::new(endpoint, vec![slot]).unwrap();
        fixture_response(StatusCode::OK, Some(encode_fixture_snapshot(&snapshot)))
    }

    fn encode_fixture_snapshot(snapshot: &BoardEndpointSnapshot) -> Vec<u8> {
        let mut encoded = vec![snapshot.slots().len() as u8];
        for slot in snapshot.slots() {
            encoded.push(slot.slot() as u8);
            encoded.extend_from_slice(&slot.revision().to_le_bytes());
            let packet = slot.packet().as_bytes();
            encoded.extend_from_slice(&(packet.len() as u32).to_le_bytes());
            encoded.extend_from_slice(packet);
        }
        encoded
    }

    fn fixture_response(status: StatusCode, body: Option<Vec<u8>>) -> Response<Full<Bytes>> {
        let mut response = Response::new(Full::new(Bytes::from(body.clone().unwrap_or_default())));
        *response.status_mut() = status;
        if body.is_some() {
            response
                .headers_mut()
                .insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
        }
        response
    }

    fn controlled_read_delay() -> (ReadDelay, std::sync::Arc<Semaphore>) {
        let permits = std::sync::Arc::new(Semaphore::new(0));
        let delay_permits = permits.clone();
        let delay: ReadDelay = std::sync::Arc::new(move || {
            let delay_permits = delay_permits.clone();
            Box::pin(async move {
                delay_permits.acquire_owned().await.unwrap().forget();
            })
        });
        (delay, permits)
    }

    async fn next_signal(receiver: &mut mpsc::UnboundedReceiver<usize>, label: &str) -> usize {
        timeout(Duration::from_secs(5), receiver.recv())
            .await
            .unwrap_or_else(|_| panic!("watchdog: {label} signal stalled"))
            .unwrap_or_else(|| panic!("{label} signal channel closed"))
    }

    async fn collect_endpoints(
        receiver: &mut mpsc::UnboundedReceiver<usize>,
        expected: usize,
        label: &str,
    ) -> HashSet<usize> {
        let mut endpoints = HashSet::new();
        while endpoints.len() < expected {
            endpoints.insert(next_signal(receiver, label).await);
        }
        endpoints
    }

    #[tokio::test]
    async fn authenticated_endpoints_are_refreshed_while_an_empty_endpoint_remains_active() {
        let mut fixture = start_fixture(FixtureScenario::EmptyEndpoint).await;
        let (read_delay, delay_permits) = controlled_read_delay();
        let mut provider = BoardRendezvousProvider::from_config(&fixture.config).unwrap();
        provider.read_delay = read_delay;
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            BOARD_ENDPOINT_COUNT,
            "initial read",
        )
        .await;
        assert_eq!(initial, (0..BOARD_ENDPOINT_COUNT).collect());
        delay_permits.add_permits(BOARD_ENDPOINT_COUNT);

        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            BOARD_ENDPOINT_COUNT - 1,
            "authenticated refresh",
        )
        .await;
        assert_eq!(refreshed, (0..BOARD_ENDPOINT_COUNT - 1).collect());
        fixture.refresh_release.send(true).unwrap();

        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap_or_else(|_| panic!("watchdog: resolve did not complete"))
            .unwrap()
            .unwrap();
        assert_eq!(discovered.address(), "127.0.0.1:4545".parse().unwrap());
    }

    #[tokio::test]
    async fn authenticated_refresh_survives_a_failed_endpoint() {
        let mut fixture = start_fixture(FixtureScenario::FailedEndpoint).await;
        let (read_delay, delay_permits) = controlled_read_delay();
        let mut provider = BoardRendezvousProvider::from_config(&fixture.config).unwrap();
        provider.read_delay = read_delay;
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            BOARD_ENDPOINT_COUNT,
            "initial read",
        )
        .await;
        assert_eq!(initial, (0..BOARD_ENDPOINT_COUNT).collect());
        delay_permits.add_permits(BOARD_ENDPOINT_COUNT);

        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            BOARD_ENDPOINT_COUNT - 1,
            "authenticated refresh after failure",
        )
        .await;
        assert_eq!(refreshed, (0..BOARD_ENDPOINT_COUNT - 1).collect());
        fixture.refresh_release.send(true).unwrap();

        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap_or_else(|_| panic!("watchdog: resolve did not complete"))
            .unwrap()
            .unwrap();
        assert_eq!(discovered.address(), "127.0.0.1:4545".parse().unwrap());
    }

    #[tokio::test]
    async fn reaching_quorum_cancels_pending_http_reads() {
        let mut fixture = start_fixture(FixtureScenario::PendingAfterFirst).await;
        let (read_delay, delay_permits) = controlled_read_delay();
        let mut provider = BoardRendezvousProvider::from_config(&fixture.config).unwrap();
        provider.read_delay = read_delay;
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            BOARD_ENDPOINT_COUNT,
            "initial read",
        )
        .await;
        assert_eq!(initial, (0..BOARD_ENDPOINT_COUNT).collect());
        delay_permits.add_permits(BOARD_ENDPOINT_COUNT);

        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            BOARD_ENDPOINT_COUNT - 1,
            "pending refresh",
        )
        .await;
        assert_eq!(refreshed, (0..BOARD_ENDPOINT_COUNT - 1).collect());
        fixture.winner_release.send(true).unwrap();

        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap_or_else(|_| panic!("watchdog: resolve did not complete"))
            .unwrap()
            .unwrap();
        assert_eq!(discovered.address(), "127.0.0.1:4545".parse().unwrap());

        let cancelled = collect_endpoints(
            &mut fixture.cancellations,
            BOARD_ENDPOINT_COUNT - 2,
            "pending read cancellation",
        )
        .await;
        assert_eq!(cancelled, (1..BOARD_ENDPOINT_COUNT - 1).collect());
    }
}

#[cfg(test)]
mod publication_tests {
    use super::{BoardEndpoint, PublicationOutcome, PublicationTaskSet};
    use tokio::sync::{mpsc, watch};

    #[tokio::test]
    async fn dispatch_starts_all_writes_before_their_completion() {
        let (started_sender, mut started_receiver) = mpsc::channel(16);
        let (completed_sender, mut completed_receiver) = mpsc::channel(16);
        let (release_sender, release_receiver) = watch::channel(false);
        let tasks = (0..16).map(|endpoint| {
            let started_sender = started_sender.clone();
            let completed_sender = completed_sender.clone();
            let mut release_receiver = release_receiver.clone();
            async move {
                started_sender.send(endpoint).await.unwrap();
                while !*release_receiver.borrow() {
                    release_receiver.changed().await.unwrap();
                }
                completed_sender.send(endpoint).await.unwrap();
                PublicationOutcome {
                    round: 0,
                    endpoint: BoardEndpoint::from_index(endpoint).unwrap(),
                    posted: true,
                }
            }
        });
        {
            let mut publications = PublicationTaskSet::new();
            publications.dispatch(tasks);
        }
        drop(started_sender);
        drop(completed_sender);

        let mut started = Vec::new();
        for _ in 0..16 {
            started.push(started_receiver.recv().await.unwrap());
        }
        started.sort_unstable();
        assert_eq!(started, (0..16).collect::<Vec<_>>());

        release_sender.send(true).unwrap();
        let mut completed = Vec::new();
        for _ in 0..16 {
            completed.push(completed_receiver.recv().await.unwrap());
        }
        completed.sort_unstable();
        assert_eq!(completed, (0..16).collect::<Vec<_>>());
    }
}

#[derive(Clone)]
pub(super) struct HttpBoardTransport {
    servers: Vec<BoardServerTarget>,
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
            "node {} endpoint {} ({}) restriction {}: {}; attempts={:?}",
            self.node.id,
            self.node.endpoint,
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
        BoardNetworkRestriction::TcpTimeout
    } else if !attempts.is_empty()
        && attempts.iter().all(|attempt| {
            attempt.family == BoardAddressFamily::Ipv6
                && matches!(attempt.outcome, BoardAddressOutcome::InvalidRemoteAddress)
        })
    {
        BoardNetworkRestriction::Ipv6Unavailable
    } else {
        BoardNetworkRestriction::TcpHandshake
    }
}

impl HttpBoardTransport {
    fn new(servers: Vec<BoardServerTarget>) -> Self {
        Self {
            servers,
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
            }),
            restriction: BoardNetworkRestriction::BoardResponse,
            attempts: Vec::new(),
            detail: error.to_string(),
        })?;
        let server = self
            .servers
            .get(endpoint.index())
            .expect("node lookup validated the board endpoint");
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
        let tcp_stream = 'connect: {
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
                let socket = match if address.is_ipv4() {
                    TcpSocket::new_v4()
                } else {
                    TcpSocket::new_v6()
                } {
                    Ok(socket) => socket,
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
                if let Err(error) = socket.bind(local_address) {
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
                let tcp_stream = match timeout(BOARD_REQUEST_TIMEOUT, socket.connect(address)).await
                {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(error)) => {
                        let error = error.to_string();
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::Failed {
                                error: error.clone(),
                            },
                        });
                        connection_errors.push(format!("{address}: {error}"));
                        continue;
                    }
                    Err(_) => {
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::TimedOut,
                        });
                        connection_errors.push(format!(
                            "{address}: TCP connect timed out after {}s",
                            BOARD_REQUEST_TIMEOUT.as_secs()
                        ));
                        continue;
                    }
                };
                attempts.push(BoardAddressAttempt {
                    address: address.to_string(),
                    family,
                    elapsed_millis: started.elapsed().as_millis(),
                    outcome: BoardAddressOutcome::Connected,
                });
                break 'connect tcp_stream;
            }
            return Err(BoardRequestError {
                node: Box::new(node.clone()),
                restriction: restriction_for_attempts(&attempts),
                attempts,
                detail: format!("board TCP connect failed: {}", connection_errors.join("; ")),
            });
        };
        let operation = if body.is_some() { "post" } else { "read" };
        let path = format!(
            "http://{}/board/v1/endpoint/{}/{}",
            server.address,
            endpoint.index(),
            operation,
        );

        let request = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|error| BoardRequestError {
                node: Box::new(node.clone()),
                restriction: BoardNetworkRestriction::Http,
                attempts: attempts.clone(),
                detail: format!("board request construction failed: {error}"),
            })?;
        let (mut send_request, connection) = match timeout(
            BOARD_REQUEST_TIMEOUT,
            http1::handshake(TokioIo::new(tcp_stream)),
        )
        .await
        {
            Ok(Ok(connection)) => connection,
            Ok(Err(error)) => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::Http,
                    attempts,
                    detail: format!("board HTTP setup failed: {error}"),
                })
            }
            Err(_) => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::Http,
                    attempts,
                    detail: format!(
                        "board HTTP setup timed out after {}s",
                        BOARD_REQUEST_TIMEOUT.as_secs()
                    ),
                })
            }
        };
        let drive_handle = tokio::spawn(connection);
        let response_result = timeout(BOARD_REQUEST_TIMEOUT, async {
            let response = send_request
                .send_request(request)
                .await
                .map_err(|error| (false, format!("board request failed: {error}")))?;
            match response.status() {
                StatusCode::OK => response
                    .into_body()
                    .collect()
                    .await
                    .map(|body| Some(body.to_bytes().to_vec()))
                    .map_err(|error| (false, format!("board response body failed: {error}"))),
                StatusCode::NO_CONTENT => Ok(None),
                status => Err((true, format!("board endpoint returned {status}"))),
            }
        })
        .await;
        drive_handle.abort();
        let response_body = match response_result {
            Ok(Ok(response_body)) => response_body,
            Ok(Err((board_response, detail))) => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: if board_response {
                        BoardNetworkRestriction::BoardResponse
                    } else {
                        BoardNetworkRestriction::Http
                    },
                    attempts,
                    detail,
                })
            }
            Err(_) => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::Http,
                    attempts,
                    detail: format!(
                        "board HTTP request timed out after {}s",
                        BOARD_REQUEST_TIMEOUT.as_secs()
                    ),
                })
            }
        };
        let board_endpoint =
            crate::BoardEndpoint::from_index(endpoint.index()).ok_or_else(|| {
                BoardRequestError {
                    node: Box::new(node.clone()),
                    restriction: BoardNetworkRestriction::BoardResponse,
                    attempts: attempts.clone(),
                    detail: "board endpoint has no board-surface identity".to_owned(),
                }
            })?;
        let snapshot = response_body
            .as_deref()
            .map(|body| decode_snapshot(board_endpoint, body))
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
