mod queue_tests {
    use super::super::provider::MultiFrontQueue;

    #[tokio::test]
    async fn ready_front_completes_while_another_front_is_pending() {
        let mut queue = MultiFrontQueue::new();
        queue.push(async { std::future::pending::<u8>().await });
        queue.push(async { 7u8 });

        let result = queue.next().await;
        assert_eq!(result, Some(7));
    }
}

mod host_tests {
    use super::super::h3::{server_name_for_address, DROPSPOT_IP_SNI};

    #[test]
    fn ip_literals_use_the_fixed_unverified_dropspot_sni() {
        assert_eq!(server_name_for_address("127.0.0.1:443"), DROPSPOT_IP_SNI);
        assert_eq!(server_name_for_address("[::1]:443"), DROPSPOT_IP_SNI);
    }

    #[test]
    fn dns_names_are_used_as_the_dropspot_sni() {
        assert_eq!(
            server_name_for_address("dropspots.example.test:443"),
            "dropspots.example.test"
        );
    }
}

mod regression_tests {
    use super::super::h3::HttpDropspotTransport;
    use super::super::provider::{DropspotRendezvousProvider, ReadDelay};
    use super::super::{DROPSPOT_REQUEST_TIMEOUT, DROPSPOT_ROUND_INTERVAL};
    use crate::{
        encode_snapshot,
        testing::{mint_portal, mint_root, seal_discovery_packet},
        ChannelGrant, DropspotCommunityConfig, DropspotEndpoint, DropspotEndpointSnapshot,
        DropspotNetworkRestriction, DropspotPacket, DropspotReadState, DropspotServerTarget,
        DropspotSlotRecord, LifecycleParameters, OperatorPolicy, PeerPolicy, PortalChannel,
        PortalChannelCodec, PortalTelemetry, PortalTrustProfile, QuorumAccumulator,
        RendezvousContext, SystemClock, DROPSPOT_COMMUNITY_SIZE, PORTAL_CHANNEL_KEY_LENGTH,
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
        attempts: Mutex<[usize; DROPSPOT_COMMUNITY_SIZE]>,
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
        config: DropspotCommunityConfig,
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
        let dropspot_endpoint =
            Endpoint::server(fixture_server_config(), "127.0.0.1:0".parse().unwrap()).unwrap();
        let address = dropspot_endpoint.local_addr().unwrap();
        let config =
            DropspotCommunityConfig::well_known_host_at("127.0.0.1", address.port()).unwrap();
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
            attempts: Mutex::new([0; DROPSPOT_COMMUNITY_SIZE]),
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
                let Some(incoming) = dropspot_endpoint.accept().await else {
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
        let certified = generate_simple_self_signed(vec!["fixture-dropspot".to_owned()]).unwrap();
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
        let Some(suffix) = request.uri().path().strip_prefix("/dropspot/v1/endpoint/") else {
            return (StatusCode::BAD_REQUEST, None);
        };
        let Some((index_text, operation)) = suffix.split_once('/') else {
            return (StatusCode::BAD_REQUEST, None);
        };
        let Ok(endpoint_index) = index_text.parse::<usize>() else {
            return (StatusCode::BAD_REQUEST, None);
        };
        if endpoint_index >= DROPSPOT_COMMUNITY_SIZE {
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
        } else if endpoint_index != DROPSPOT_COMMUNITY_SIZE - 1 {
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

        if endpoint_index == DROPSPOT_COMMUNITY_SIZE - 1 {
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
        let endpoint = DropspotEndpoint::from_index(endpoint_index).unwrap();
        let packet = seal_discovery_packet(
            state.profile.clone(),
            state.grant.clone(),
            endpoint,
            generation,
            round,
            &state.rendezvous,
        );
        let slot = DropspotSlotRecord::new(0, round + 1, packet).unwrap();
        let snapshot = DropspotEndpointSnapshot::new(endpoint, vec![slot]).unwrap();
        encode_snapshot(&snapshot)
    }

    fn fixture_snapshot_body_with_rounds(
        state: &FixtureState,
        endpoint_index: usize,
        positions: &[(u64, u64)],
    ) -> Vec<u8> {
        let endpoint = DropspotEndpoint::from_index(endpoint_index).unwrap();
        let slots = positions
            .iter()
            .enumerate()
            .map(|(slot, (generation, round))| {
                DropspotSlotRecord::new(
                    slot,
                    round + 1,
                    crate::testing::seal_discovery_packet(
                        state.profile.clone(),
                        state.grant.clone(),
                        endpoint,
                        *generation,
                        *round,
                        &state.rendezvous,
                    ),
                )
                .unwrap()
            })
            .collect();
        encode_snapshot(&DropspotEndpointSnapshot::new(endpoint, slots).unwrap())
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
            outcome: DropspotReadState,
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
        fn publication_outcome(&self, round: u64, endpoint: DropspotEndpoint, posted: bool) {
            self.events
                .lock()
                .unwrap()
                .push(TelemetryEvent::Publication {
                    round,
                    endpoint: endpoint.index(),
                    posted,
                });
        }

        fn read_outcome(&self, endpoint: DropspotEndpoint, outcome: &DropspotReadState) {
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
    async fn dropspot_client_accepts_an_arbitrary_self_signed_certificate() {
        let fixture = start_fixture(FixtureScenario::EmptyEndpoint).await;
        let transport = HttpDropspotTransport::new(fixture.config.servers.clone());
        let response = transport
            .request_detailed(DropspotEndpoint::from_index(0).unwrap(), None)
            .await
            .unwrap();
        assert!(response.snapshot.is_some());
    }

    #[tokio::test]
    async fn dropspot_client_rejects_a_non_h3_alpn() {
        let endpoint = Endpoint::server(
            fixture_server_config_with_alpn(b"dropspot-not-h3"),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let address = endpoint.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            if let Some(incoming) = endpoint.accept().await {
                let _ = incoming.await;
            }
        });
        let config =
            DropspotCommunityConfig::well_known_host_at("127.0.0.1", address.port()).unwrap();
        let transport = HttpDropspotTransport::new(config.servers.clone());
        let error = transport
            .request_detailed(DropspotEndpoint::from_index(0).unwrap(), None)
            .await
            .unwrap_err();
        assert!(matches!(
            error.restriction,
            DropspotNetworkRestriction::QuicHandshake | DropspotNetworkRestriction::Request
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
        let servers = (0..DROPSPOT_COMMUNITY_SIZE)
            .map(|index| {
                DropspotServerTarget::new(
                    format!("dropspot-{index:02}"),
                    stalled_address.to_string(),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let transport = HttpDropspotTransport::new(servers);
        let request = tokio::spawn(async move {
            transport
                .request_detailed(DropspotEndpoint::from_index(0).unwrap(), None)
                .await
        });

        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(DROPSPOT_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;

        let error = request.await.unwrap().unwrap_err();
        assert_eq!(error.restriction, DropspotNetworkRestriction::QuicTimeout);
        assert!(error.detail.contains("QUIC handshake deadline expired"));
        assert!(!error.to_string().contains(&stalled_address.to_string()));
    }

    #[tokio::test(start_paused = true)]
    async fn slow_h3_response_expires_with_a_request_response_phase() {
        let mut fixture = start_fixture(FixtureScenario::SlowResponse).await;
        let transport = HttpDropspotTransport::new(fixture.config.servers.clone());
        let request = tokio::spawn(async move {
            transport
                .request_detailed(DropspotEndpoint::from_index(0).unwrap(), None)
                .await
        });

        assert_eq!(fixture.initial_requests.recv().await, Some(0));
        tokio::time::advance(DROPSPOT_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;

        let error = request.await.unwrap().unwrap_err();
        assert_eq!(error.restriction, DropspotNetworkRestriction::Request);
        assert!(error
            .detail
            .contains("HTTP/3 request/response deadline expired"));
        fixture.refresh_release.send(true).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn source_bindings_receive_independent_logical_request_budgets() {
        let mut fixture = start_fixture(FixtureScenario::SlowPost).await;
        let bindings_path = std::env::temp_dir().join(format!(
            "portal-dropspot-source-bindings-{}",
            std::process::id()
        ));
        std::fs::write(&bindings_path, "127.0.0.1\n127.0.0.2\n").unwrap();
        let mut transport = HttpDropspotTransport::new(fixture.config.servers.clone());
        transport.source_file = Some(bindings_path.clone());
        let bindings = transport.source_bindings();
        assert_eq!(bindings.len(), 2);
        let first_binding = bindings[0];
        let second_binding = bindings[1];
        let first_transport = transport.clone();
        let first = tokio::spawn(async move {
            first_transport
                .post_from_source(
                    DropspotEndpoint::from_index(0).unwrap(),
                    DropspotPacket::new(vec![0; 1]),
                    first_binding,
                )
                .await
        });
        assert_eq!(fixture.post_requests.recv().await, Some(0));
        tokio::time::advance(DROPSPOT_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        let first_error = first.await.unwrap().unwrap_err();
        assert!(first_error
            .to_string()
            .contains("HTTP/3 request/response deadline expired"));

        let second_transport = transport.clone();
        let second = tokio::spawn(async move {
            second_transport
                .post_from_source(
                    DropspotEndpoint::from_index(0).unwrap(),
                    DropspotPacket::new(vec![0; 1]),
                    second_binding,
                )
                .await
        });
        assert_eq!(fixture.post_requests.recv().await, Some(0));
        tokio::time::advance(DROPSPOT_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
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
        let endpoint_zero = DropspotEndpoint::from_index(0).unwrap();
        let endpoint_one = DropspotEndpoint::from_index(1).unwrap();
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
            let endpoint = DropspotEndpoint::from_index(endpoint_index).unwrap();
            let packet = publisher.seal(endpoint, 1, 0, &fixture.rendezvous).unwrap();
            capped.inspect_snapshot(endpoint, [packet]).unwrap();
        }
        let endpoint = DropspotEndpoint::from_index(3).unwrap();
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
            for endpoint_index in 0..DROPSPOT_COMMUNITY_SIZE {
                let endpoint = DropspotEndpoint::from_index(endpoint_index).unwrap();
                let packet = publisher.seal(endpoint, 1, 0, &fixture.rendezvous).unwrap();
                quorum.inspect_snapshot(endpoint, [packet]).unwrap();
                requests += 1;
            }
        }
        let retained = quorum.buffered_candidate_count();
        assert_eq!(retained, DROPSPOT_COMMUNITY_SIZE);
        println!(
            "candidate-retention measurement: n_endpoints={} snapshot_slots=1 iterations=2 requests={} retained_entries={} elapsed_ms={}",
            DROPSPOT_COMMUNITY_SIZE,
            requests,
            retained,
            started.elapsed().as_millis()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn all_authenticated_no_block_refresh_waits_for_round_interval() {
        let mut fixture = start_fixture(FixtureScenario::AllAuthenticated).await;
        let mut provider =
            DropspotRendezvousProvider::from_config(&fixture.config, fixture.profile.clone())
                .unwrap();
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            DROPSPOT_COMMUNITY_SIZE,
            "all-authenticated initial read",
        )
        .await;
        assert_eq!(initial, (0..DROPSPOT_COMMUNITY_SIZE).collect());
        assert!(fixture.refresh_requests.try_recv().is_err());

        tokio::time::advance(DROPSPOT_ROUND_INTERVAL - Duration::from_millis(1)).await;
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
            DropspotRendezvousProvider::from_config(&fixture.config, fixture.profile.clone())
                .unwrap();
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
            DropspotRendezvousProvider::from_config(&fixture.config, fixture.profile.clone())
                .unwrap();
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
        let mut provider = DropspotRendezvousProvider::with_telemetry(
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
            DROPSPOT_COMMUNITY_SIZE,
            "telemetry initial read",
        )
        .await;
        assert_eq!(initial, (0..DROPSPOT_COMMUNITY_SIZE).collect());
        delay_permits.add_permits(DROPSPOT_COMMUNITY_SIZE);
        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            DROPSPOT_COMMUNITY_SIZE - 1,
            "telemetry authenticated refresh",
        )
        .await;
        assert_eq!(refreshed, (0..DROPSPOT_COMMUNITY_SIZE - 1).collect());
        fixture.refresh_release.send(true).unwrap();
        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(discovered.address(), "127.0.0.1:4545".parse().unwrap());

        let expected_publications = DROPSPOT_COMMUNITY_SIZE * fixture.channel.required_rounds();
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
                    outcome: DropspotReadState::Present { .. },
                    ..
                }
            )
        }));
        for event in events {
            match event {
                TelemetryEvent::Publication {
                    endpoint, posted, ..
                } => {
                    assert!(endpoint < DROPSPOT_COMMUNITY_SIZE);
                    assert!(posted);
                }
                TelemetryEvent::Read { endpoint, outcome } => {
                    assert!(endpoint < DROPSPOT_COMMUNITY_SIZE);
                    assert!(!matches!(outcome, DropspotReadState::Failed { .. }));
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
            DropspotRendezvousProvider::from_config(&fixture.config, fixture.profile.clone())
                .unwrap();
        provider.read_delay = read_delay;
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            DROPSPOT_COMMUNITY_SIZE,
            "initial read",
        )
        .await;
        assert_eq!(initial, (0..DROPSPOT_COMMUNITY_SIZE).collect());
        delay_permits.add_permits(DROPSPOT_COMMUNITY_SIZE);

        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            DROPSPOT_COMMUNITY_SIZE - 1,
            "authenticated refresh",
        )
        .await;
        assert_eq!(refreshed, (0..DROPSPOT_COMMUNITY_SIZE - 1).collect());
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
            DropspotRendezvousProvider::from_config(&fixture.config, fixture.profile.clone())
                .unwrap();
        provider.read_delay = read_delay;
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            DROPSPOT_COMMUNITY_SIZE,
            "initial read",
        )
        .await;
        assert_eq!(initial, (0..DROPSPOT_COMMUNITY_SIZE).collect());
        delay_permits.add_permits(DROPSPOT_COMMUNITY_SIZE);

        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            DROPSPOT_COMMUNITY_SIZE - 1,
            "authenticated refresh after failure",
        )
        .await;
        assert_eq!(refreshed, (0..DROPSPOT_COMMUNITY_SIZE - 1).collect());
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
            DropspotRendezvousProvider::from_config(&fixture.config, fixture.profile.clone())
                .unwrap();
        provider.read_delay = read_delay;
        let channel = fixture.channel.clone();
        let profile = fixture.profile.clone();
        let grant = fixture.grant.clone();
        let resolve_task =
            tokio::spawn(async move { provider.resolve(profile, grant, &channel).await });

        let initial = collect_endpoints(
            &mut fixture.initial_requests,
            DROPSPOT_COMMUNITY_SIZE,
            "initial read",
        )
        .await;
        assert_eq!(initial, (0..DROPSPOT_COMMUNITY_SIZE).collect());
        delay_permits.add_permits(DROPSPOT_COMMUNITY_SIZE);

        let refreshed = collect_endpoints(
            &mut fixture.refresh_requests,
            DROPSPOT_COMMUNITY_SIZE - 1,
            "pending refresh",
        )
        .await;
        assert_eq!(refreshed, (0..DROPSPOT_COMMUNITY_SIZE - 1).collect());
        fixture.winner_release.send(true).unwrap();

        let discovered = timeout(Duration::from_secs(5), resolve_task)
            .await
            .unwrap_or_else(|_| panic!("watchdog: resolve did not complete"))
            .unwrap()
            .unwrap();
        assert_eq!(discovered.address(), "127.0.0.1:4545".parse().unwrap());

        let cancelled = collect_endpoints(
            &mut fixture.cancellations,
            DROPSPOT_COMMUNITY_SIZE - 2,
            "pending read cancellation",
        )
        .await;
        assert_eq!(cancelled, (1..DROPSPOT_COMMUNITY_SIZE - 1).collect());
    }
}

mod publication_tests {
    use super::super::provider::{PublicationOutcome, PublicationTaskSet};
    use crate::DropspotEndpoint;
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
                    endpoint: DropspotEndpoint::from_index(endpoint).unwrap(),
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
