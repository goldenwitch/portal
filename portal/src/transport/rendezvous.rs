use std::{
    collections::HashMap,
    future::Future,
    net::{IpAddr, SocketAddr},
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant as StdInstant},
};

use super::{
    decode_snapshot, parse_source_bindings, wildcard_bind_for, BoardAddressAttempt,
    BoardAddressFamily, BoardAddressOutcome, BoardConfig, BoardDiscoveryError, BoardError,
    BoardNetworkRestriction, BoardNodeIdentity, BoardReadState, BoardServerTarget,
    BOARD_REQUEST_TIMEOUT, BOARD_ROUND_INTERVAL,
};
use crate::{
    quorum::{ContiguousBlock, QuorumAccumulator},
    AuthenticatedDiscovery, BoardEndpoint, BoardEndpointSnapshot, BoardPacket, BoardProfile,
    ChannelGrant, PortalChannel, PortalChannelCodec, PortalTrustProfile, ProtocolPayload,
    RendezvousContext, BOARD_ENDPOINT_COUNT,
};
use bytes::{Buf, Bytes};
use futures::{
    future::{BoxFuture, FutureExt},
    stream::FuturesUnordered,
    StreamExt,
};
use h3::error::ConnectionError;
use h3_quinn::{
    quinn::{self, crypto::rustls::QuicClientConfig, Endpoint},
    Connection as H3Connection,
};
use http::{header::CONTENT_TYPE, Method, Request, StatusCode};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, Error as RustlsError,
};
#[cfg(test)]
use tokio::task::JoinSet;
use tokio::time::{timeout, Instant};

const BOARD_ALPN: &[u8] = b"h3";

pub trait PortalTelemetry: Send + Sync {
    fn publication_outcome(&self, _round: u64, _endpoint: BoardEndpoint, _posted: bool) {}

    fn read_outcome(&self, _endpoint: BoardEndpoint, _outcome: &BoardReadState) {}

    fn resolve_committed(&self, _generation: u64, _start_round: u64, _width: usize) {}
}

#[derive(Debug, Default)]
pub struct NoTelemetry;

impl PortalTelemetry for NoTelemetry {}

pub struct BoardRendezvousProvider {
    transport: HttpBoardTransport,
    profile: BoardProfile,
    trust_profile: Arc<PortalTrustProfile>,
    publications: PublicationTaskSet,
    read_delay: ReadDelay,
    telemetry: Arc<dyn PortalTelemetry>,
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

struct PublicationTaskSet {
    telemetry: Arc<dyn PortalTelemetry>,
}

impl PublicationTaskSet {
    fn new() -> Self {
        Self {
            telemetry: Arc::new(NoTelemetry),
        }
    }

    fn with_telemetry(telemetry: Arc<dyn PortalTelemetry>) -> Self {
        Self { telemetry }
    }

    fn dispatch<I, F>(&mut self, tasks: I)
    where
        I: IntoIterator<Item = F>,
        F: Future<Output = PublicationOutcome> + Send + 'static,
    {
        let telemetry = self.telemetry.clone();
        for task in tasks {
            let telemetry = telemetry.clone();
            tokio::spawn(async move {
                if let Ok(outcome) = AssertUnwindSafe(task).catch_unwind().await {
                    telemetry.publication_outcome(outcome.round, outcome.endpoint, outcome.posted);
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
        Result<BoardRequestResponse, BoardRequestError>,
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
            let result = transport.request_detailed(endpoint, None).await;
            (endpoint, result)
        });
    }

    async fn next(
        &mut self,
    ) -> Option<(
        BoardEndpoint,
        Result<BoardRequestResponse, BoardRequestError>,
    )> {
        self.fronts.next().await
    }
}

impl BoardRendezvousProvider {
    pub fn from_config(
        config: &BoardConfig,
        trust_profile: Arc<PortalTrustProfile>,
    ) -> Result<Self, BoardError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: BoardProfile::standard(),
            trust_profile,
            publications: PublicationTaskSet::new(),
            read_delay: default_read_delay(),
            telemetry: Arc::new(NoTelemetry),
        })
    }

    pub fn with_telemetry(
        config: &BoardConfig,
        trust_profile: Arc<PortalTrustProfile>,
        telemetry: Arc<dyn PortalTelemetry>,
    ) -> Result<Self, BoardError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: BoardProfile::standard(),
            trust_profile,
            publications: PublicationTaskSet::with_telemetry(telemetry.clone()),
            read_delay: default_read_delay(),
            telemetry,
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
                        if transport
                            .post_from_source(endpoint, packet.clone(), source_address)
                            .await
                            .is_ok()
                        {
                            posted = true;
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
    ) -> Result<AuthenticatedDiscovery, BoardError> {
        let peer_policy = profile
            .peer_policy_by_identity_digest(grant.endpoint_identity_digest())
            .map_err(|error| format!("board discovery peer policy failed: {error}"))?
            .clone();
        let codec = PortalChannelCodec::for_operator(profile, grant, peer_policy.clone())
            .map_err(|error| format!("board discovery codec failed: {error}"))?;
        let mut quorum = QuorumAccumulator::new(channel.clone(), codec)?;
        loop {
            if let Some(block) = self.read_round(&mut quorum).await? {
                match RendezvousContext::decode_board_payload(block.payload().as_bytes()) {
                    Ok(rendezvous) => {
                        let accepted = quorum.commit(&block);
                        if accepted {
                            self.telemetry.resolve_committed(
                                block.generation(),
                                block.start_round(),
                                block.assignments().len(),
                            );
                            return Ok(AuthenticatedDiscovery::from_rendezvous(
                                rendezvous,
                                block.generation(),
                                block.start_round(),
                                peer_policy.clone(),
                            ));
                        }
                    }
                    Err(_) => {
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
            let response = match result {
                Ok(response) => response,
                Err(error) => {
                    let outcome = BoardReadState::Failed {
                        restriction: error.restriction,
                        error: error.detail.clone(),
                    };
                    self.telemetry.read_outcome(endpoint, &outcome);
                    reads.enqueue(endpoint, true);
                    continue;
                }
            };
            let outcome = match response.body.as_ref() {
                Some(body) => BoardReadState::Present { bytes: body.len() },
                None => BoardReadState::Empty,
            };
            self.telemetry.read_outcome(endpoint, &outcome);
            let snapshot = response.snapshot;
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

    fn profile(&self) -> Option<&Arc<PortalTrustProfile>> {
        Some(&self.trust_profile)
    }

    fn announce<'a>(
        &'a mut self,
        _profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
        rendezvous: &'a RendezvousContext,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async move {
            self.publish_once(
                self.trust_profile.clone(),
                grant.clone(),
                channel,
                rendezvous,
            )
            .await
            .map_err(Into::into)
        })
    }

    fn discover<'a>(
        &'a mut self,
        _profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
    ) -> BoxFuture<'a, Result<AuthenticatedDiscovery, Self::Error>> {
        Box::pin(async move {
            self.resolve(self.trust_profile.clone(), grant.clone(), channel)
                .await
                .map_err(Into::into)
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
mod host_tests {
    use super::{server_name_for_address, BOARD_IP_SNI};

    #[test]
    fn ip_literals_use_the_fixed_unverified_board_sni() {
        assert_eq!(server_name_for_address("127.0.0.1:443"), BOARD_IP_SNI);
        assert_eq!(server_name_for_address("[::1]:443"), BOARD_IP_SNI);
    }

    #[test]
    fn dns_names_are_used_as_the_board_sni() {
        assert_eq!(
            server_name_for_address("boards.example.test:443"),
            "boards.example.test"
        );
    }
}

#[cfg(test)]
mod regression_tests {
    use super::{ReadDelay, BOARD_REQUEST_TIMEOUT, BOARD_ROUND_INTERVAL};
    use crate::{
        encode_snapshot,
        mint::{mint_portal, mint_root},
        BoardConfig, BoardEndpoint, BoardEndpointSnapshot, BoardNetworkRestriction, BoardPacket,
        BoardReadState, BoardRendezvousProvider, BoardServerTarget, BoardSlotRecord, ChannelGrant,
        LifecycleParameters, OperatorPolicy, PeerPolicy, PortalChannel, PortalChannelCodec,
        PortalTelemetry, PortalTrustProfile, QuorumAccumulator, RendezvousContext, SystemClock,
        BOARD_ENDPOINT_COUNT, PORTAL_CHANNEL_KEY_LENGTH,
    };
    use bytes::Bytes;
    use h3_quinn::{
        quinn::{self, crypto::rustls::QuicServerConfig, Endpoint},
        Connection as H3Connection,
    };
    use http::{header::CONTENT_TYPE, Method, Request, Response, StatusCode};
    use rcgen::generate_simple_self_signed;
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::{
        collections::HashSet,
        sync::Arc,
        time::{Duration, Instant as StdInstant},
    };
    use tokio::{
        sync::{mpsc, watch, Mutex, Semaphore},
        task::JoinHandle,
        time::timeout,
    };

    #[derive(Clone, Copy)]
    enum FixtureScenario {
        EmptyEndpoint,
        AllAuthenticated,
        FailedEndpoint,
        PendingAfterFirst,
        RepeatablePublication,
        SlowPost,
        SlowResponse,
        StaggeredGenerations,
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
        post_requests: mpsc::UnboundedSender<usize>,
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
        rendezvous: RendezvousContext,
        profile: std::sync::Arc<PortalTrustProfile>,
        publication_profile: std::sync::Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        initial_requests: mpsc::UnboundedReceiver<usize>,
        refresh_requests: mpsc::UnboundedReceiver<usize>,
        post_requests: mpsc::UnboundedReceiver<usize>,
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
        start_fixture_with_parameters(scenario, LifecycleParameters::default()).await
    }

    async fn start_fixture_with_parameters(
        scenario: FixtureScenario,
        parameters: LifecycleParameters,
    ) -> ReadFixture {
        let board_endpoint =
            Endpoint::server(fixture_server_config(), "127.0.0.1:0".parse().unwrap()).unwrap();
        let address = board_endpoint.local_addr().unwrap();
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
            .parameters(parameters)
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
            .parameters(parameters)
            .build()
            .unwrap();
        let (initial_sender, initial_requests) = mpsc::unbounded_channel();
        let (refresh_sender, refresh_requests) = mpsc::unbounded_channel();
        let (post_sender, post_requests) = mpsc::unbounded_channel();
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
            post_requests: post_sender,
            refresh_release: refresh_receiver,
            winner_release: winner_receiver,
            cancellations: cancellation_sender,
        });
        let fixture_grant = state.grant.clone();
        let publication_profile = state.profile.clone();
        let fixture_rendezvous = state.rendezvous.clone();
        let server = tokio::spawn(async move {
            loop {
                let Some(incoming) = board_endpoint.accept().await else {
                    break;
                };
                let state = state.clone();
                tokio::spawn(async move {
                    let Ok(connection) = incoming.await else {
                        return;
                    };
                    serve_fixture_connection(connection, state).await;
                });
            }
        });
        ReadFixture {
            config,
            channel,
            rendezvous: fixture_rendezvous,
            profile: operator_profile,
            publication_profile,
            grant: fixture_grant,
            initial_requests,
            refresh_requests,
            post_requests,
            cancellations,
            refresh_release,
            winner_release,
            server,
        }
    }

    fn fixture_server_config() -> quinn::ServerConfig {
        fixture_server_config_with_alpn(b"h3")
    }

    fn fixture_server_config_with_alpn(alpn: &[u8]) -> quinn::ServerConfig {
        let certified = generate_simple_self_signed(vec!["fixture-board".to_owned()]).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls_config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![certified.cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                    certified.signing_key.serialize_der(),
                )),
            )
            .unwrap();
        tls_config.alpn_protocols = vec![alpn.to_vec()];
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls_config).unwrap()))
    }

    async fn serve_fixture_connection(
        connection: quinn::Connection,
        state: std::sync::Arc<FixtureState>,
    ) {
        let Ok(mut h3_connection) =
            h3::server::Connection::new(H3Connection::new(connection.clone())).await
        else {
            return;
        };
        while let Ok(Some(resolver)) = h3_connection.accept().await {
            let state = state.clone();
            let connection = connection.clone();
            tokio::spawn(async move {
                let Ok((request, mut stream)) = resolver.resolve_request().await else {
                    return;
                };
                let (status, body) =
                    handle_fixture_request(request, &mut stream, state, connection).await;
                let mut response = Response::new(());
                *response.status_mut() = status;
                if body.is_some() {
                    response
                        .headers_mut()
                        .insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
                }
                if stream.send_response(response).await.is_err() {
                    return;
                }
                if let Some(body) = body {
                    if stream.send_data(Bytes::from(body)).await.is_err() {
                        return;
                    }
                }
                let _ = stream.finish().await;
            });
        }
    }

    async fn handle_fixture_request<S>(
        request: Request<()>,
        stream: &mut h3::server::RequestStream<S, Bytes>,
        state: std::sync::Arc<FixtureState>,
        connection: quinn::Connection,
    ) -> (StatusCode, Option<Vec<u8>>)
    where
        S: h3::quic::BidiStream<Bytes>,
    {
        if request.method() != Method::POST {
            return (StatusCode::METHOD_NOT_ALLOWED, None);
        }
        let Some(suffix) = request.uri().path().strip_prefix("/board/v1/endpoint/") else {
            return (StatusCode::BAD_REQUEST, None);
        };
        let Some((index_text, operation)) = suffix.split_once('/') else {
            return (StatusCode::BAD_REQUEST, None);
        };
        let Ok(endpoint_index) = index_text.parse::<usize>() else {
            return (StatusCode::BAD_REQUEST, None);
        };
        if endpoint_index >= BOARD_ENDPOINT_COUNT {
            return (StatusCode::BAD_REQUEST, None);
        }
        if operation == "post" {
            while stream.recv_data().await.is_ok_and(|chunk| chunk.is_some()) {}
            let _ = state.post_requests.send(endpoint_index);
            if matches!(state.scenario, FixtureScenario::SlowPost) {
                let mut release = state.refresh_release.clone();
                while !*release.borrow() {
                    release.changed().await.unwrap();
                }
            }
            return (StatusCode::NO_CONTENT, None);
        }
        if operation != "read" {
            return (StatusCode::BAD_REQUEST, None);
        }
        let attempt = {
            let mut attempts = state.attempts.lock().await;
            let attempt = attempts[endpoint_index];
            attempts[endpoint_index] += 1;
            attempt
        };
        if attempt == 0 {
            let _ = state.initial_requests.send(endpoint_index);
        } else if endpoint_index != BOARD_ENDPOINT_COUNT - 1 {
            let _ = state.refresh_requests.send(endpoint_index);
        }

        if matches!(state.scenario, FixtureScenario::RepeatablePublication) {
            return (
                StatusCode::OK,
                Some(fixture_snapshot_body_with_rounds(
                    &state,
                    endpoint_index,
                    &[(1, 0), (1, 1)],
                )),
            );
        }

        if matches!(state.scenario, FixtureScenario::AllAuthenticated) {
            if attempt > 0 {
                let mut release = state.refresh_release.clone();
                while !*release.borrow() {
                    release.changed().await.unwrap();
                }
                let _ = state.refresh_requests.send(endpoint_index);
            }
            let round = if attempt > 0 { 1 } else { 0 };
            return (
                StatusCode::OK,
                Some(fixture_snapshot_body(&state, endpoint_index, round)),
            );
        }

        if endpoint_index == BOARD_ENDPOINT_COUNT - 1 {
            if attempt > 0 {
                let mut release = state.refresh_release.clone();
                while !*release.borrow() {
                    release.changed().await.unwrap();
                }
                let _ = state.refresh_requests.send(endpoint_index);
            }
            let status = match state.scenario {
                FixtureScenario::FailedEndpoint => StatusCode::SERVICE_UNAVAILABLE,
                FixtureScenario::EmptyEndpoint
                | FixtureScenario::AllAuthenticated
                | FixtureScenario::PendingAfterFirst
                | FixtureScenario::RepeatablePublication
                | FixtureScenario::SlowPost
                | FixtureScenario::SlowResponse
                | FixtureScenario::StaggeredGenerations => StatusCode::NO_CONTENT,
            };
            return (status, None);
        }
        if attempt == 0 {
            if matches!(state.scenario, FixtureScenario::SlowResponse) && endpoint_index == 0 {
                let mut release = state.refresh_release.clone();
                while !*release.borrow() {
                    release.changed().await.unwrap();
                }
            }
            if matches!(state.scenario, FixtureScenario::StaggeredGenerations)
                && (2..=3).contains(&endpoint_index)
            {
                let mut release = state.refresh_release.clone();
                while !*release.borrow() {
                    release.changed().await.unwrap();
                }
            }
            let (generation, round) =
                if matches!(state.scenario, FixtureScenario::StaggeredGenerations) {
                    if endpoint_index == 1 {
                        (1, 1)
                    } else if endpoint_index == 3 {
                        (99, 1)
                    } else if endpoint_index == 2 {
                        (99, 0)
                    } else {
                        (1, 0)
                    }
                } else {
                    (state.channel.generation(), 0)
                };
            return (
                StatusCode::OK,
                Some(fixture_snapshot_body_at(
                    &state,
                    endpoint_index,
                    generation,
                    round,
                )),
            );
        }

        if matches!(state.scenario, FixtureScenario::PendingAfterFirst) && endpoint_index != 0 {
            let _guard = PendingReadGuard {
                endpoint: endpoint_index,
                cancellations: state.cancellations.clone(),
            };
            tokio::select! {
                _ = std::future::pending::<()>() => {}
                _ = connection.closed() => {}
            }
            return (StatusCode::INTERNAL_SERVER_ERROR, None);
        }
        let mut release = match state.scenario {
            FixtureScenario::PendingAfterFirst if endpoint_index == 0 => {
                state.winner_release.clone()
            }
            FixtureScenario::EmptyEndpoint
            | FixtureScenario::AllAuthenticated
            | FixtureScenario::FailedEndpoint
            | FixtureScenario::PendingAfterFirst
            | FixtureScenario::RepeatablePublication
            | FixtureScenario::SlowPost
            | FixtureScenario::SlowResponse
            | FixtureScenario::StaggeredGenerations => state.refresh_release.clone(),
        };
        while !*release.borrow() {
            release.changed().await.unwrap();
        }
        (
            StatusCode::OK,
            Some(fixture_snapshot_body(&state, endpoint_index, 1)),
        )
    }

    fn fixture_snapshot_body(state: &FixtureState, endpoint_index: usize, round: u64) -> Vec<u8> {
        fixture_snapshot_body_at(state, endpoint_index, state.channel.generation(), round)
    }

    fn fixture_snapshot_body_at(
        state: &FixtureState,
        endpoint_index: usize,
        generation: u64,
        round: u64,
    ) -> Vec<u8> {
        let endpoint = BoardEndpoint::from_index(endpoint_index).unwrap();
        let packet = PortalChannelCodec::for_endpoint(state.profile.clone(), state.grant.clone())
            .unwrap()
            .seal(endpoint, generation, round, &state.rendezvous)
            .unwrap();
        let slot = BoardSlotRecord::new(0, round + 1, packet).unwrap();
        let snapshot = BoardEndpointSnapshot::new(endpoint, vec![slot]).unwrap();
        encode_snapshot(&snapshot)
    }

    fn fixture_snapshot_body_with_rounds(
        state: &FixtureState,
        endpoint_index: usize,
        positions: &[(u64, u64)],
    ) -> Vec<u8> {
        let endpoint = BoardEndpoint::from_index(endpoint_index).unwrap();
        let codec =
            PortalChannelCodec::for_endpoint(state.profile.clone(), state.grant.clone()).unwrap();
        let slots = positions
            .iter()
            .enumerate()
            .map(|(slot, (generation, round))| {
                BoardSlotRecord::new(
                    slot,
                    round + 1,
                    codec
                        .seal(endpoint, *generation, *round, &state.rendezvous)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect();
        encode_snapshot(&BoardEndpointSnapshot::new(endpoint, slots).unwrap())
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TelemetryEvent {
        Publication {
            round: u64,
            endpoint: usize,
            posted: bool,
        },
        Read {
            endpoint: usize,
            outcome: BoardReadState,
        },
        Commit {
            generation: u64,
            start_round: u64,
            width: usize,
        },
    }

    #[derive(Default)]
    struct RecordingTelemetry {
        events: std::sync::Mutex<Vec<TelemetryEvent>>,
    }

    impl PortalTelemetry for RecordingTelemetry {
        fn publication_outcome(&self, round: u64, endpoint: BoardEndpoint, posted: bool) {
            self.events
                .lock()
                .unwrap()
                .push(TelemetryEvent::Publication {
                    round,
                    endpoint: endpoint.index(),
                    posted,
                });
        }

        fn read_outcome(&self, endpoint: BoardEndpoint, outcome: &BoardReadState) {
            self.events.lock().unwrap().push(TelemetryEvent::Read {
                endpoint: endpoint.index(),
                outcome: outcome.clone(),
            });
        }

        fn resolve_committed(&self, generation: u64, start_round: u64, width: usize) {
            self.events.lock().unwrap().push(TelemetryEvent::Commit {
                generation,
                start_round,
                width,
            });
        }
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
    async fn board_client_accepts_an_arbitrary_self_signed_certificate() {
        let fixture = start_fixture(FixtureScenario::EmptyEndpoint).await;
        let transport = super::HttpBoardTransport::new(fixture.config.servers.clone());
        let response = transport
            .request_detailed(BoardEndpoint::from_index(0).unwrap(), None)
            .await
            .unwrap();
        assert!(response.snapshot.is_some());
    }

    #[tokio::test]
    async fn board_client_rejects_a_non_h3_alpn() {
        let endpoint = Endpoint::server(
            fixture_server_config_with_alpn(b"board-not-h3"),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let address = endpoint.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            if let Some(incoming) = endpoint.accept().await {
                let _ = incoming.await;
            }
        });
        let config = BoardConfig::well_known_host_at("127.0.0.1", address.port()).unwrap();
        let transport = super::HttpBoardTransport::new(config.servers.clone());
        let error = transport
            .request_detailed(BoardEndpoint::from_index(0).unwrap(), None)
            .await
            .unwrap_err();
        assert!(matches!(
            error.restriction,
            BoardNetworkRestriction::QuicHandshake | BoardNetworkRestriction::Request
        ));
        let display = error.to_string();
        assert!(!display.contains("127.0.0.1"));
        assert!(!display.contains("attempts="));
        accept_task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_quic_handshake_expires_with_a_handshake_phase() {
        let stalled_socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let stalled_address = stalled_socket.local_addr().unwrap();
        let servers = (0..BOARD_ENDPOINT_COUNT)
            .map(|index| {
                BoardServerTarget::new(format!("board-{index:02}"), stalled_address.to_string())
            })
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let transport = super::HttpBoardTransport::new(servers);
        let request = tokio::spawn(async move {
            transport
                .request_detailed(BoardEndpoint::from_index(0).unwrap(), None)
                .await
        });

        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(BOARD_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;

        let error = request.await.unwrap().unwrap_err();
        assert_eq!(error.restriction, BoardNetworkRestriction::QuicTimeout);
        assert!(error.detail.contains("QUIC handshake deadline expired"));
        assert!(!error.to_string().contains(&stalled_address.to_string()));
    }

    #[tokio::test(start_paused = true)]
    async fn slow_h3_response_expires_with_a_request_response_phase() {
        let mut fixture = start_fixture(FixtureScenario::SlowResponse).await;
        let transport = super::HttpBoardTransport::new(fixture.config.servers.clone());
        let request = tokio::spawn(async move {
            transport
                .request_detailed(BoardEndpoint::from_index(0).unwrap(), None)
                .await
        });

        assert_eq!(fixture.initial_requests.recv().await, Some(0));
        tokio::time::advance(BOARD_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;

        let error = request.await.unwrap().unwrap_err();
        assert_eq!(error.restriction, BoardNetworkRestriction::Request);
        assert!(error
            .detail
            .contains("HTTP/3 request/response deadline expired"));
        fixture.refresh_release.send(true).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn source_bindings_receive_independent_logical_request_budgets() {
        let mut fixture = start_fixture(FixtureScenario::SlowPost).await;
        let bindings_path = std::env::temp_dir().join(format!(
            "portal-board-source-bindings-{}",
            std::process::id()
        ));
        std::fs::write(&bindings_path, "127.0.0.1\n127.0.0.2\n").unwrap();
        let mut transport = super::HttpBoardTransport::new(fixture.config.servers.clone());
        transport.source_file = Some(bindings_path.clone());
        let bindings = transport.source_bindings();
        assert_eq!(bindings.len(), 2);
        let first_binding = bindings[0];
        let second_binding = bindings[1];
        let first_transport = transport.clone();
        let first = tokio::spawn(async move {
            first_transport
                .post_from_source(
                    BoardEndpoint::from_index(0).unwrap(),
                    BoardPacket::new(vec![0; 1]),
                    first_binding,
                )
                .await
        });
        assert_eq!(fixture.post_requests.recv().await, Some(0));
        tokio::time::advance(BOARD_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        let first_error = first.await.unwrap().unwrap_err();
        assert!(first_error
            .to_string()
            .contains("HTTP/3 request/response deadline expired"));

        let second_transport = transport.clone();
        let second = tokio::spawn(async move {
            second_transport
                .post_from_source(
                    BoardEndpoint::from_index(0).unwrap(),
                    BoardPacket::new(vec![0; 1]),
                    second_binding,
                )
                .await
        });
        assert_eq!(fixture.post_requests.recv().await, Some(0));
        tokio::time::advance(BOARD_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        let second_error = second.await.unwrap().unwrap_err();
        assert!(second_error
            .to_string()
            .contains("HTTP/3 request/response deadline expired"));
        fixture.refresh_release.send(true).unwrap();
        let _ = std::fs::remove_file(bindings_path);
    }

    fn discovery_codecs(fixture: &ReadFixture) -> (QuorumAccumulator, PortalChannelCodec) {
        let peer_policy = fixture
            .profile
            .peer_policy_by_identity_digest(fixture.grant.endpoint_identity_digest())
            .unwrap()
            .clone();
        let reader = PortalChannelCodec::for_operator(
            fixture.profile.clone(),
            fixture.grant.clone(),
            peer_policy,
        )
        .unwrap();
        let quorum = QuorumAccumulator::new(fixture.channel.clone(), reader).unwrap();
        let publisher = PortalChannelCodec::for_endpoint(
            fixture.publication_profile.clone(),
            fixture.grant.clone(),
        )
        .unwrap();
        (quorum, publisher)
    }

    #[tokio::test]
    async fn candidate_cap_preserves_cross_read_matches_before_exhaustion() {
        let parameters =
            LifecycleParameters::new(3_600, 86_400, 3_600, 30, 3_600, 30, 64, 64, 3, 256).unwrap();
        let fixture =
            start_fixture_with_parameters(FixtureScenario::EmptyEndpoint, parameters).await;
        let (mut quorum, publisher) = discovery_codecs(&fixture);
        let endpoint_zero = BoardEndpoint::from_index(0).unwrap();
        let endpoint_one = BoardEndpoint::from_index(1).unwrap();
        let first = publisher
            .seal(endpoint_zero, 1, 0, &fixture.rendezvous)
            .unwrap();
        let second = publisher
            .seal(endpoint_one, 1, 1, &fixture.rendezvous)
            .unwrap();
        assert!(quorum
            .inspect_snapshot(endpoint_zero, [first])
            .unwrap()
            .block()
            .is_none());
        let block = quorum
            .inspect_snapshot(endpoint_one, [second])
            .unwrap()
            .into_block()
            .expect("cross-read quorum remains available below the cap");
        assert_eq!(block.generation(), 1);
        assert_eq!(block.start_round(), 0);

        let (mut capped, publisher) = discovery_codecs(&fixture);
        for endpoint_index in 0..3 {
            let endpoint = BoardEndpoint::from_index(endpoint_index).unwrap();
            let packet = publisher.seal(endpoint, 1, 0, &fixture.rendezvous).unwrap();
            capped.inspect_snapshot(endpoint, [packet]).unwrap();
        }
        let endpoint = BoardEndpoint::from_index(3).unwrap();
        let packet = publisher.seal(endpoint, 1, 0, &fixture.rendezvous).unwrap();
        assert_eq!(
            capped.inspect_snapshot(endpoint, [packet]).unwrap_err(),
            crate::DiscoveryError::CapacityExceeded
        );
        assert_eq!(capped.buffered_candidate_count(), 3);
    }

    #[tokio::test]
    async fn bounded_candidate_retention_measurement_is_reported_by_the_test() {
        let fixture = start_fixture(FixtureScenario::EmptyEndpoint).await;
        let (mut quorum, publisher) = discovery_codecs(&fixture);
        let started = StdInstant::now();
        let mut requests = 0;
        for _ in 0..2 {
            for endpoint_index in 0..BOARD_ENDPOINT_COUNT {
                let endpoint = BoardEndpoint::from_index(endpoint_index).unwrap();
                let packet = publisher.seal(endpoint, 1, 0, &fixture.rendezvous).unwrap();
                quorum.inspect_snapshot(endpoint, [packet]).unwrap();
                requests += 1;
            }
        }
        let retained = quorum.buffered_candidate_count();
        assert_eq!(retained, BOARD_ENDPOINT_COUNT);
        println!(
            "candidate-retention measurement: n_endpoints={} snapshot_slots=1 iterations=2 requests={} retained_entries={} elapsed_ms={}",
            BOARD_ENDPOINT_COUNT,
            requests,
            retained,
            started.elapsed().as_millis()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn all_authenticated_no_block_refresh_waits_for_round_interval() {
        let mut fixture = start_fixture(FixtureScenario::AllAuthenticated).await;
        let mut provider =
            BoardRendezvousProvider::from_config(&fixture.config, fixture.profile.clone()).unwrap();
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            BOARD_ENDPOINT_COUNT,
            "all-authenticated initial read",
        )
        .await;
        assert_eq!(initial, (0..BOARD_ENDPOINT_COUNT).collect());
        assert!(fixture.refresh_requests.try_recv().is_err());

        tokio::time::advance(BOARD_ROUND_INTERVAL - Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert!(fixture.refresh_requests.try_recv().is_err());
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert!(fixture.refresh_requests.recv().await.is_some());
        resolve_task.abort();
        fixture.refresh_release.send(true).unwrap();
    }

    #[tokio::test]
    async fn staggered_generations_return_the_first_satisfactory_block() {
        let mut fixture = start_fixture(FixtureScenario::StaggeredGenerations).await;
        let mut provider =
            BoardRendezvousProvider::from_config(&fixture.config, fixture.profile.clone()).unwrap();
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let mut ready = HashSet::new();
        while !ready.contains(&0) || !ready.contains(&1) {
            ready
                .insert(next_signal(&mut fixture.initial_requests, "staggered initial read").await);
        }
        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(discovered.generation(), 1);
        assert_eq!(discovered.round(), 0);
        fixture.refresh_release.send(true).unwrap();
    }

    #[tokio::test]
    async fn repeated_resolve_allows_the_same_active_publication() {
        let fixture = start_fixture(FixtureScenario::RepeatablePublication).await;
        let mut provider =
            BoardRendezvousProvider::from_config(&fixture.config, fixture.profile.clone()).unwrap();
        let first = timeout(
            Duration::from_secs(5),
            provider.resolve(
                fixture.profile.clone(),
                fixture.grant.clone(),
                &fixture.channel,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let second = timeout(
            Duration::from_secs(5),
            provider.resolve(
                fixture.profile.clone(),
                fixture.grant.clone(),
                &fixture.channel,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(first.generation(), second.generation());
        assert_eq!(first.round(), second.round());
        assert_eq!(first.rendezvous(), second.rendezvous());
    }

    #[tokio::test]
    async fn telemetry_events_are_redacted_during_loopback_publish_and_resolve() {
        let mut fixture = start_fixture(FixtureScenario::EmptyEndpoint).await;
        let telemetry = Arc::new(RecordingTelemetry::default());
        let (read_delay, delay_permits) = controlled_read_delay();
        let mut provider = BoardRendezvousProvider::with_telemetry(
            &fixture.config,
            fixture.profile.clone(),
            telemetry.clone(),
        )
        .unwrap();
        provider.read_delay = read_delay;
        provider
            .publish_once(
                fixture.publication_profile.clone(),
                fixture.grant.clone(),
                &fixture.channel,
                &fixture.rendezvous,
            )
            .await
            .unwrap();

        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });
        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            BOARD_ENDPOINT_COUNT,
            "telemetry initial read",
        )
        .await;
        assert_eq!(initial, (0..BOARD_ENDPOINT_COUNT).collect());
        delay_permits.add_permits(BOARD_ENDPOINT_COUNT);
        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            BOARD_ENDPOINT_COUNT - 1,
            "telemetry authenticated refresh",
        )
        .await;
        assert_eq!(refreshed, (0..BOARD_ENDPOINT_COUNT - 1).collect());
        fixture.refresh_release.send(true).unwrap();
        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(discovered.address(), "127.0.0.1:4545".parse().unwrap());

        let expected_publications = BOARD_ENDPOINT_COUNT * fixture.channel.required_rounds();
        let event_wait = timeout(Duration::from_secs(5), async {
            loop {
                let (publication_count, has_commit) = {
                    let events = telemetry.events.lock().unwrap();
                    (
                        events
                            .iter()
                            .filter(|event| matches!(event, TelemetryEvent::Publication { .. }))
                            .count(),
                        events
                            .iter()
                            .any(|event| matches!(event, TelemetryEvent::Commit { .. })),
                    )
                };
                if publication_count == expected_publications && has_commit {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        if event_wait.is_err() {
            let events = telemetry.events.lock().unwrap().clone();
            panic!("telemetry events did not settle: {events:?}");
        }
        let events = telemetry.events.lock().unwrap().clone();
        assert!(events.iter().any(|event| {
            matches!(
                event,
                TelemetryEvent::Read {
                    outcome: BoardReadState::Present { .. },
                    ..
                }
            )
        }));
        for event in events {
            match event {
                TelemetryEvent::Publication {
                    endpoint, posted, ..
                } => {
                    assert!(endpoint < BOARD_ENDPOINT_COUNT);
                    assert!(posted);
                }
                TelemetryEvent::Read { endpoint, outcome } => {
                    assert!(endpoint < BOARD_ENDPOINT_COUNT);
                    assert!(!matches!(outcome, BoardReadState::Failed { .. }));
                }
                TelemetryEvent::Commit {
                    generation,
                    start_round,
                    width,
                } => {
                    assert_eq!(generation, 1);
                    assert_eq!(start_round, 0);
                    assert_eq!(width, 2);
                }
            }
        }
    }

    #[tokio::test]
    async fn authenticated_endpoints_are_refreshed_while_an_empty_endpoint_remains_active() {
        let mut fixture = start_fixture(FixtureScenario::EmptyEndpoint).await;
        let (read_delay, delay_permits) = controlled_read_delay();
        let mut provider =
            BoardRendezvousProvider::from_config(&fixture.config, fixture.profile.clone()).unwrap();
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
        let mut provider =
            BoardRendezvousProvider::from_config(&fixture.config, fixture.profile.clone()).unwrap();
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
        let mut provider =
            BoardRendezvousProvider::from_config(&fixture.config, fixture.profile.clone()).unwrap();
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
    endpoints: Arc<Mutex<HashMap<SocketAddr, Endpoint>>>,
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
            "board endpoint {} restriction {}: {}",
            self.node.endpoint, self.restriction, self.detail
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
        BoardNetworkRestriction::QuicTimeout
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
    fn new(servers: Vec<BoardServerTarget>) -> Self {
        Self {
            servers,
            source_file: std::env::var_os("PORTAL_BOARD_SOURCE_FILE").map(PathBuf::from),
            endpoints: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(super) fn node(&self, endpoint: BoardEndpoint) -> Result<BoardNodeIdentity, BoardError> {
        let server = self
            .servers
            .get(endpoint.index())
            .ok_or("board endpoint has no known server")?;
        Ok(server.node_identity(endpoint.index()))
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
                        additional_errors.push(error.detail.clone());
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
        let deadline = Instant::now() + BOARD_REQUEST_TIMEOUT;
        let server = self
            .servers
            .get(endpoint.index())
            .ok_or_else(|| BoardRequestError {
                node: Box::new(BoardNodeIdentity {
                    endpoint: endpoint.index(),
                    id: format!("board-{index:02}", index = endpoint.index()),
                    address: String::new(),
                }),
                restriction: BoardNetworkRestriction::BoardResponse,
                attempts: Vec::new(),
                detail: "board endpoint has no known server".to_owned(),
            })?;
        let node = server.node_identity(endpoint.index());
        let mut addresses = if let Ok(address) = server.address.parse::<SocketAddr>() {
            vec![address]
        } else {
            match remaining_timeout(deadline) {
                Some(remaining) => {
                    match timeout(remaining, tokio::net::lookup_host(&server.address)).await {
                        Ok(result) => result
                            .map_err(|_| BoardRequestError {
                                node: Box::new(node.clone()),
                                restriction: BoardNetworkRestriction::DnsResolution,
                                attempts: Vec::new(),
                                detail: "board DNS resolution failed".to_owned(),
                            })?
                            .collect::<Vec<_>>(),
                        Err(_) => {
                            return Err(BoardRequestError {
                                node: Box::new(node.clone()),
                                restriction: BoardNetworkRestriction::DnsResolution,
                                attempts: Vec::new(),
                                detail: "board DNS resolution deadline expired".to_owned(),
                            })
                        }
                    }
                }
                None => {
                    return Err(BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::DnsResolution,
                        attempts: Vec::new(),
                        detail: "board DNS resolution deadline expired".to_owned(),
                    })
                }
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
        let quic_connection = 'connect: {
            for address in addresses {
                let started = StdInstant::now();
                let family = address_family(address);
                let local_address = match source_address {
                    Some(source) if address_family(source) != family => continue,
                    Some(source) => source,
                    None => wildcard_bind_for(address),
                };
                let endpoint_handle = match self.endpoint_for(local_address) {
                    Ok(endpoint_handle) => endpoint_handle,
                    Err(error) => {
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::LocalBindFailed { error },
                        });
                        continue;
                    }
                };
                let config = match board_client_config() {
                    Ok(config) => config,
                    Err(error) => {
                        return Err(BoardRequestError {
                            node: Box::new(node.clone()),
                            restriction: BoardNetworkRestriction::Request,
                            attempts,
                            detail: error,
                        });
                    }
                };
                if remaining_timeout(deadline).is_none() {
                    attempts.push(BoardAddressAttempt {
                        address: address.to_string(),
                        family,
                        elapsed_millis: started.elapsed().as_millis(),
                        outcome: BoardAddressOutcome::TimedOut,
                    });
                    return Err(BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::QuicTimeout,
                        attempts,
                        detail: "board QUIC handshake deadline expired".to_owned(),
                    });
                }
                let server_name = server_name_for_address(&server.address);
                let connecting = match endpoint_handle.connect_with(config, address, &server_name) {
                    Ok(connecting) => connecting,
                    Err(error) => {
                        let invalid_address =
                            matches!(error, quinn::ConnectError::InvalidRemoteAddress(_));
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: if invalid_address {
                                BoardAddressOutcome::InvalidRemoteAddress
                            } else {
                                BoardAddressOutcome::Failed {
                                    error: error.to_string(),
                                }
                            },
                        });
                        continue;
                    }
                };
                let Some(remaining) = remaining_timeout(deadline) else {
                    attempts.push(BoardAddressAttempt {
                        address: address.to_string(),
                        family,
                        elapsed_millis: started.elapsed().as_millis(),
                        outcome: BoardAddressOutcome::TimedOut,
                    });
                    return Err(BoardRequestError {
                        node: Box::new(node.clone()),
                        restriction: BoardNetworkRestriction::QuicTimeout,
                        attempts,
                        detail: "board QUIC handshake deadline expired".to_owned(),
                    });
                };
                let connection = match timeout(remaining, connecting).await {
                    Ok(Ok(connection)) => connection,
                    Ok(Err(error)) => {
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: if matches!(error, quinn::ConnectionError::TimedOut) {
                                BoardAddressOutcome::TimedOut
                            } else {
                                BoardAddressOutcome::Failed {
                                    error: error.to_string(),
                                }
                            },
                        });
                        continue;
                    }
                    Err(_) => {
                        attempts.push(BoardAddressAttempt {
                            address: address.to_string(),
                            family,
                            elapsed_millis: started.elapsed().as_millis(),
                            outcome: BoardAddressOutcome::TimedOut,
                        });
                        return Err(BoardRequestError {
                            node: Box::new(node.clone()),
                            restriction: BoardNetworkRestriction::QuicTimeout,
                            attempts,
                            detail: "board QUIC handshake deadline expired".to_owned(),
                        });
                    }
                };
                attempts.push(BoardAddressAttempt {
                    address: address.to_string(),
                    family,
                    elapsed_millis: started.elapsed().as_millis(),
                    outcome: BoardAddressOutcome::Connected,
                });
                break 'connect connection;
            }
            return Err(BoardRequestError {
                node: Box::new(node.clone()),
                restriction: restriction_for_attempts(&attempts),
                attempts,
                detail: "board QUIC connection failed".to_owned(),
            });
        };
        let operation = if body.is_some() { "post" } else { "read" };
        let path = format!("/board/v1/endpoint/{}/{}", endpoint.index(), operation);
        let Some(remaining) = remaining_timeout(deadline) else {
            return Err(BoardRequestError {
                node: Box::new(node),
                restriction: BoardNetworkRestriction::Request,
                attempts,
                detail: "board HTTP/3 request/response deadline expired".to_owned(),
            });
        };
        let response_result = timeout(
            remaining,
            request_over_connection(quic_connection, &server.address, path, body),
        )
        .await;
        let (status, response_body) = match response_result {
            Ok(Ok(response)) => response,
            Ok(Err(detail)) => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::Request,
                    attempts,
                    detail,
                })
            }
            Err(_) => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::Request,
                    attempts,
                    detail: "board HTTP/3 request/response deadline expired".to_owned(),
                })
            }
        };
        let response_body = match status {
            StatusCode::OK => response_body,
            StatusCode::NO_CONTENT => None,
            StatusCode::PAYLOAD_TOO_LARGE => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::BoardResponse,
                    attempts,
                    detail: "board endpoint rejected an oversized packet".to_owned(),
                })
            }
            _ => {
                return Err(BoardRequestError {
                    node: Box::new(node),
                    restriction: BoardNetworkRestriction::BoardResponse,
                    attempts,
                    detail: "board endpoint returned an error response".to_owned(),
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

    fn endpoint_for(&self, local_bind: SocketAddr) -> Result<Endpoint, String> {
        let mut endpoints = self
            .endpoints
            .lock()
            .map_err(|_| "board QUIC endpoint cache is unavailable".to_owned())?;
        if let Some(endpoint) = endpoints.get(&local_bind) {
            return Ok(endpoint.clone());
        }
        let endpoint = Endpoint::client(local_bind)
            .map_err(|_| "board QUIC local socket bind failed".to_owned())?;
        endpoints.insert(local_bind, endpoint.clone());
        Ok(endpoint)
    }
}

fn remaining_timeout(deadline: Instant) -> Option<Duration> {
    deadline.checked_duration_since(Instant::now())
}

fn configured_host(address: &str) -> String {
    if let Ok(socket) = address.parse::<SocketAddr>() {
        return socket.ip().to_string();
    }
    if let Some(rest) = address.strip_prefix('[') {
        if let Some((host, _)) = rest.split_once(']') {
            return host.to_owned();
        }
    }
    address
        .rsplit_once(':')
        .map(|(host, _)| host.to_owned())
        .unwrap_or_else(|| address.to_owned())
}

fn server_name_for_address(address: &str) -> String {
    let host = configured_host(address);
    if host.parse::<IpAddr>().is_ok() {
        return BOARD_IP_SNI.to_owned();
    }
    if ServerName::try_from(host.clone()).is_ok() {
        host
    } else {
        BOARD_IP_SNI.to_owned()
    }
}

const BOARD_IP_SNI: &str = "board.invalid";

#[derive(Debug)]
struct BoardServerVerifier;

impl ServerCertVerifier for BoardServerVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn board_client_config() -> Result<quinn::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls_config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| "board TLS 1.3 configuration failed".to_owned())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(BoardServerVerifier))
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![BOARD_ALPN.to_vec()];
    tls_config.enable_early_data = false;
    tls_config.resumption = rustls::client::Resumption::disabled();
    Ok(quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(tls_config)
            .map_err(|_| "board QUIC client configuration failed".to_owned())?,
    )))
}

async fn request_over_connection(
    connection: quinn::Connection,
    server_address: &str,
    path: String,
    body: Option<Vec<u8>>,
) -> Result<(StatusCode, Option<Vec<u8>>), String> {
    let (mut driver, mut send_request) = h3::client::new(H3Connection::new(connection.clone()))
        .await
        .map_err(|_| "board HTTP/3 connection setup failed".to_owned())?;
    let driver_task = tokio::spawn(async move {
        let _: ConnectionError = std::future::poll_fn(|context| driver.poll_close(context)).await;
    });
    let result = async {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("https://{server_address}{path}"))
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(())
            .map_err(|_| "board HTTP/3 request construction failed".to_owned())?;
        let mut stream = send_request
            .send_request(request)
            .await
            .map_err(|_| "board HTTP/3 request failed".to_owned())?;
        if let Some(body) = body {
            stream
                .send_data(Bytes::from(body))
                .await
                .map_err(|_| "board HTTP/3 request body failed".to_owned())?;
        }
        stream
            .finish()
            .await
            .map_err(|_| "board HTTP/3 request finish failed".to_owned())?;
        let response = stream
            .recv_response()
            .await
            .map_err(|_| "board HTTP/3 response failed".to_owned())?;
        let status = response.status();
        let response_body = if status == StatusCode::OK {
            let mut body = Vec::new();
            while let Some(chunk) = stream
                .recv_data()
                .await
                .map_err(|_| "board HTTP/3 response body failed".to_owned())?
            {
                body.extend_from_slice(chunk.chunk());
            }
            Some(body)
        } else {
            None
        };
        Ok((status, response_body))
    }
    .await;
    connection.close(quinn::VarInt::from_u32(0), b"board request complete");
    driver_task.abort();
    result
}
