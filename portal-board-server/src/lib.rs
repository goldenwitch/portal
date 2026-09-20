#![forbid(unsafe_code)]

use std::{error::Error, net::SocketAddr, sync::Arc};

use bytes::{Buf, Bytes};
use h3::error::Code;
use h3_quinn::{
    quinn::{self, crypto::rustls::QuicServerConfig, Endpoint},
    Connection as H3Connection,
};
use http::{
    header::{HeaderValue, CONTENT_TYPE},
    Method, Request, Response, StatusCode,
};
use portal::{encode_snapshot, Board, BoardEndpoint, BoardError, BoardPacket, BOARD_PACKET_BYTES};
use rcgen::generate_simple_self_signed;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::sync::Mutex;

const BOARD_ALPN: &[u8] = b"h3";
const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

pub type ServerError = Box<dyn Error + Send + Sync>;

pub async fn run<B>(listen: SocketAddr, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    let endpoint = Endpoint::server(server_config()?, listen)?;
    serve(endpoint, board).await
}

async fn serve<B>(endpoint: Endpoint, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    let state = Arc::new(Mutex::new(board));
    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        tokio::spawn(async move {
            let Ok(connection) = incoming.await else {
                return;
            };
            let _ = serve_connection(connection, state).await;
        });
    }
    Ok(())
}

async fn serve_connection<B>(
    connection: quinn::Connection,
    state: Arc<Mutex<B>>,
) -> Result<(), ServerError>
where
    B: Board,
{
    let mut h3_connection = h3::server::Connection::new(H3Connection::new(connection)).await?;
    while let Some(resolver) = h3_connection.accept().await? {
        let state = state.clone();
        tokio::spawn(async move {
            let Ok((request, mut stream)) = resolver.resolve_request().await else {
                return;
            };
            let _ = handle_request(request, &mut stream, state).await;
        });
    }
    Ok(())
}

async fn handle_request<B, S>(
    request: Request<()>,
    stream: &mut h3::server::RequestStream<S, Bytes>,
    state: Arc<Mutex<B>>,
) -> Result<(), ServerError>
where
    B: Board,
    S: h3::quic::BidiStream<Bytes>,
{
    if request.method() != Method::POST {
        return send_response(stream, StatusCode::METHOD_NOT_ALLOWED, None).await;
    }

    let Some(suffix) = request.uri().path().strip_prefix(BOARD_PATH_PREFIX) else {
        return send_response(stream, StatusCode::BAD_REQUEST, None).await;
    };
    let Some((index_text, operation)) = suffix.split_once('/') else {
        return send_response(stream, StatusCode::BAD_REQUEST, None).await;
    };
    let Ok(index) = index_text.parse::<usize>() else {
        return send_response(stream, StatusCode::BAD_REQUEST, None).await;
    };
    let Some(endpoint) = BoardEndpoint::from_index(index) else {
        return send_response(stream, StatusCode::BAD_REQUEST, None).await;
    };

    match operation {
        "post" => {
            let body = match read_limited_body(stream).await {
                Ok(body) => body,
                Err(BodyLimitError::TooLarge) => {
                    return send_response(stream, StatusCode::PAYLOAD_TOO_LARGE, None).await;
                }
                Err(BodyLimitError::Stream) => {
                    return send_response(stream, StatusCode::BAD_REQUEST, None).await;
                }
                Err(BodyLimitError::TooShort) => {
                    return send_response(stream, StatusCode::BAD_REQUEST, None).await;
                }
            };
            let status = match state.lock().await.post(endpoint, BoardPacket::new(body)) {
                Ok(_) => StatusCode::NO_CONTENT,
                Err(BoardError::WrongPacketSize { actual, expected }) if actual > expected => {
                    StatusCode::PAYLOAD_TOO_LARGE
                }
                Err(BoardError::WrongPacketSize { .. }) => StatusCode::BAD_REQUEST,
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            send_response(stream, status, None).await
        }
        "read" => {
            let snapshot = state.lock().await.read(endpoint);
            send_response(
                stream,
                if snapshot.is_empty() {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::OK
                },
                (!snapshot.is_empty()).then(|| encode_snapshot(&snapshot)),
            )
            .await
        }
        _ => send_response(stream, StatusCode::METHOD_NOT_ALLOWED, None).await,
    }
}

enum BodyLimitError {
    TooLarge,
    TooShort,
    Stream,
}

async fn read_limited_body<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, BodyLimitError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::with_capacity(BOARD_PACKET_BYTES);
    while let Some(chunk) = stream
        .recv_data()
        .await
        .map_err(|_| BodyLimitError::Stream)?
    {
        if body.len().saturating_add(chunk.remaining()) > BOARD_PACKET_BYTES {
            stream.stop_sending(Code::H3_REQUEST_CANCELLED);
            return Err(BodyLimitError::TooLarge);
        }
        body.extend_from_slice(chunk.chunk());
    }
    if body.len() != BOARD_PACKET_BYTES {
        return Err(BodyLimitError::TooShort);
    }
    Ok(body)
}

async fn send_response<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    status: StatusCode,
    body: Option<Vec<u8>>,
) -> Result<(), ServerError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    let mut response = Response::new(());
    *response.status_mut() = status;
    if body.is_some() {
        response.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
    }
    stream.send_response(response).await?;
    if let Some(body) = body {
        stream.send_data(Bytes::from(body)).await?;
    }
    stream.finish().await?;
    Ok(())
}

fn server_config() -> Result<quinn::ServerConfig, ServerError> {
    let certified = generate_simple_self_signed(vec!["board".to_owned()])?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls_config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![certified.cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                certified.signing_key.serialize_der(),
            )),
        )?;
    tls_config.alpn_protocols = vec![BOARD_ALPN.to_vec()];
    tls_config.max_early_data_size = 0;
    tls_config.send_tls13_tickets = 0;
    tls_config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    Ok(quinn::ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(tls_config)?,
    )))
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, future::poll_fn, sync::Arc, time::Duration};

    use super::*;
    use h3::error::ConnectionError;
    use h3_quinn::{
        quinn::{self, crypto::rustls::QuicClientConfig, Endpoint},
        Connection as H3Connection, OpenStreams,
    };
    use portal::{
        ActionValidity, Board, BoardEndpoint, BoardEndpointSnapshot, BoardError, BoardPacket,
        ChannelGrant, InMemoryBoard, OperatorPolicy, PeerPolicy, PortalSessionState,
    };
    use rcgen::generate_simple_self_signed;
    use rustls::{
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::{verify_tls12_signature, verify_tls13_signature},
        pki_types::{CertificateDer, ServerName, UnixTime},
        DigitallySignedStruct, Error as RustlsError, SignatureScheme,
    };
    use tokio::{sync::mpsc, task::JoinHandle};

    struct TestClient {
        _endpoint: Endpoint,
        connection: quinn::Connection,
        send_request: h3::client::SendRequest<OpenStreams, Bytes>,
        driver: JoinHandle<ConnectionError>,
    }

    impl Drop for TestClient {
        fn drop(&mut self) {
            self.connection
                .close(quinn::VarInt::from_u32(0), b"test complete");
            self.driver.abort();
        }
    }

    impl TestClient {
        async fn connect(address: SocketAddr) -> Result<Self, ServerError> {
            let endpoint = Endpoint::client("0.0.0.0:0".parse().unwrap())?;
            let connection = endpoint
                .connect_with(test_client_config()?, address, "board.invalid")?
                .await?;
            let (mut driver, send_request) =
                h3::client::new(H3Connection::new(connection.clone())).await?;
            let driver =
                tokio::spawn(async move { poll_fn(|context| driver.poll_close(context)).await });
            Ok(Self {
                _endpoint: endpoint,
                connection,
                send_request,
                driver,
            })
        }

        async fn request(
            &mut self,
            path: &str,
            body: Bytes,
        ) -> Result<(StatusCode, Vec<u8>), ServerError> {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("https://board.invalid{path}"))
                .body(())?;
            let mut stream = self.send_request.send_request(request).await?;
            if !body.is_empty() {
                stream.send_data(body).await?;
            }
            stream.finish().await?;
            let response = stream.recv_response().await?;
            let mut response_body = Vec::new();
            while let Some(chunk) = stream.recv_data().await? {
                response_body.extend_from_slice(chunk.chunk());
            }
            Ok((response.status(), response_body))
        }
    }

    #[derive(Debug)]
    struct TestVerifier;

    impl ServerCertVerifier for TestVerifier {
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

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    fn test_client_config() -> Result<quinn::ClientConfig, ServerError> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls_config = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(TestVerifier))
            .with_no_client_auth();
        tls_config.alpn_protocols = vec![BOARD_ALPN.to_vec()];
        Ok(quinn::ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls_config)?,
        )))
    }

    fn test_server_config(alpn: &[u8]) -> Result<quinn::ServerConfig, ServerError> {
        let certified = generate_simple_self_signed(vec!["arbitrary-board".to_owned()])?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls_config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![certified.cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(
                        certified.signing_key.serialize_der(),
                    ),
                ),
            )?;
        tls_config.alpn_protocols = vec![alpn.to_vec()];
        Ok(quinn::ServerConfig::with_crypto(Arc::new(
            QuicServerConfig::try_from(tls_config)?,
        )))
    }

    fn spawn_board_server<B: Board>(board: B) -> (SocketAddr, JoinHandle<Result<(), ServerError>>) {
        let endpoint = Endpoint::server(
            test_server_config(BOARD_ALPN).unwrap(),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let address = endpoint.local_addr().unwrap();
        let server = tokio::spawn(serve(endpoint, board));
        (address, server)
    }

    struct ObservingBoard {
        board: InMemoryBoard,
        successful_endpoints: HashSet<usize>,
        outcomes: mpsc::UnboundedSender<(usize, bool)>,
        packets: Option<Arc<std::sync::Mutex<Vec<Vec<u8>>>>>,
    }

    impl ObservingBoard {
        fn new(
            successful_endpoints: impl IntoIterator<Item = usize>,
            outcomes: mpsc::UnboundedSender<(usize, bool)>,
        ) -> Self {
            Self {
                board: InMemoryBoard::new(),
                successful_endpoints: successful_endpoints.into_iter().collect(),
                outcomes,
                packets: None,
            }
        }

        fn with_packets(
            successful_endpoints: impl IntoIterator<Item = usize>,
            outcomes: mpsc::UnboundedSender<(usize, bool)>,
            packets: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
        ) -> Self {
            Self {
                board: InMemoryBoard::new(),
                successful_endpoints: successful_endpoints.into_iter().collect(),
                outcomes,
                packets: Some(packets),
            }
        }
    }

    impl Board for ObservingBoard {
        fn post(
            &mut self,
            endpoint: BoardEndpoint,
            packet: BoardPacket,
        ) -> Result<usize, BoardError> {
            let endpoint_index = endpoint.index();
            if !self.successful_endpoints.contains(&endpoint_index) {
                let _ = self.outcomes.send((endpoint_index, false));
                return Err(BoardError::RandomnessUnavailable);
            }
            if let Some(packets) = &self.packets {
                packets
                    .lock()
                    .expect("packet observation lock")
                    .push(packet.as_bytes().to_vec());
            }
            let result = self.board.post(endpoint, packet);
            let _ = self.outcomes.send((endpoint_index, result.is_ok()));
            result
        }

        fn read(&self, endpoint: BoardEndpoint) -> BoardEndpointSnapshot {
            self.board.read(endpoint)
        }
    }

    async fn collect_publication_outcomes(
        outcome_receiver: &mut mpsc::UnboundedReceiver<(usize, bool)>,
    ) -> Vec<(usize, bool)> {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut outcomes = Vec::with_capacity(portal::BOARD_ENDPOINT_COUNT);
            for _ in 0..portal::BOARD_ENDPOINT_COUNT {
                outcomes.push(
                    outcome_receiver
                        .recv()
                        .await
                        .ok_or("publication outcome channel closed")?,
                );
            }
            Ok::<_, &'static str>(outcomes)
        })
        .await
        .expect("publication watchdog detected a stalled board outcome")
        .expect("publication outcome channel closed before all board posts ran")
    }

    async fn announce_with_outcomes(
        successful_endpoints: impl IntoIterator<Item = usize>,
    ) -> (PortalSessionState, Vec<(usize, bool)>) {
        let (outcome_sender, mut outcome_receiver) = mpsc::unbounded_channel();
        let (board_address, board_server) =
            spawn_board_server(ObservingBoard::new(successful_endpoints, outcome_sender));
        let board_config =
            portal::BoardConfig::well_known_host_at("127.0.0.1", board_address.port()).unwrap();
        let channel = portal::PortalChannel::new(
            "portal-e2e",
            "portal.e2e.v1",
            [0x5a; portal::PORTAL_CHANNEL_KEY_LENGTH],
            1,
        )
        .unwrap();
        let rendezvous = portal::RendezvousContext::new_with_nonce(
            "127.0.0.1:4545",
            "endpoint.test",
            [0x44; 32],
        )
        .unwrap();
        let (endpoint_profile, _, selector) = tunnel_profiles();
        let mut session = portal::PortalSession::new(
            portal::BoardRendezvousProvider::from_config(&board_config, endpoint_profile.clone())
                .unwrap(),
            channel,
            endpoint_profile,
            selector,
        )
        .unwrap();

        session.announce(rendezvous).await.unwrap();
        let state = session.state();
        let outcomes = collect_publication_outcomes(&mut outcome_receiver).await;
        board_server.abort();
        (state, outcomes)
    }

    #[tokio::test]
    async fn announcement_state_tracks_dispatch_across_write_outcomes() {
        let cases = [
            (Vec::new(), 0),
            (vec![0], 1),
            (
                (0..portal::BOARD_ENDPOINT_COUNT).collect(),
                portal::BOARD_ENDPOINT_COUNT,
            ),
        ];
        for (successful_endpoints, successful_count) in cases {
            let (state, outcomes) = announce_with_outcomes(successful_endpoints).await;
            assert_eq!(state, PortalSessionState::Announced);
            assert_eq!(outcomes.len(), portal::BOARD_ENDPOINT_COUNT);
            assert_eq!(
                outcomes
                    .iter()
                    .filter(|(_, successful)| *successful)
                    .count(),
                successful_count
            );
        }
    }

    #[tokio::test]
    async fn plain_http_round_trips_opaque_packet_bytes() {
        let (address, server) = spawn_board_server(InMemoryBoard::new());
        let mut client = TestClient::connect(address).await.unwrap();
        let packet = Bytes::from(vec![0x00; BOARD_PACKET_BYTES]);
        let (status, _) = client
            .request("/board/v1/endpoint/03/post", packet.clone())
            .await
            .unwrap();
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, snapshot) = client
            .request("/board/v1/endpoint/03/read", Bytes::new())
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        let snapshot =
            portal::decode_snapshot(BoardEndpoint::from_index(3).unwrap(), &snapshot).unwrap();
        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(
            snapshot.slots()[0].packet().as_bytes().len(),
            BOARD_PACKET_BYTES
        );
        assert_eq!(snapshot.slots()[0].packet().as_bytes(), packet.as_ref());

        server.abort();
    }

    #[tokio::test]
    async fn client_accepts_arbitrary_self_signed_board_certificate() {
        let (address, server) = spawn_board_server(InMemoryBoard::new());
        let mut client = TestClient::connect(address).await.unwrap();
        let (status, body) = client
            .request("/board/v1/endpoint/00/read", Bytes::new())
            .await
            .unwrap();
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn client_rejects_non_h3_alpn() {
        let endpoint = Endpoint::server(
            test_server_config(b"board-not-h3").unwrap(),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let address = endpoint.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            if let Some(incoming) = endpoint.accept().await {
                let _ = incoming.await;
            }
        });
        let client_endpoint = Endpoint::client("0.0.0.0:0".parse().unwrap()).unwrap();
        let result = client_endpoint
            .connect_with(test_client_config().unwrap(), address, "board.invalid")
            .unwrap()
            .await;
        assert!(result.is_err());
        accept_task.abort();
    }

    #[tokio::test]
    async fn oversize_post_is_rejected_before_board_receives_the_packet() {
        let (outcome_sender, mut outcome_receiver) = mpsc::unbounded_channel();
        let (address, server) = spawn_board_server(ObservingBoard::new(
            0..portal::BOARD_ENDPOINT_COUNT,
            outcome_sender,
        ));
        let mut client = TestClient::connect(address).await.unwrap();
        let (status, _) = client
            .request(
                "/board/v1/endpoint/00/post",
                Bytes::from(vec![0x5a; portal::BOARD_PACKET_BYTES + 1]),
            )
            .await
            .unwrap();
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(outcome_receiver.try_recv().is_err());
        server.abort();
    }

    #[tokio::test]
    async fn undersize_post_is_rejected_before_board_receives_the_packet() {
        let (outcome_sender, mut outcome_receiver) = mpsc::unbounded_channel();
        let (address, server) = spawn_board_server(ObservingBoard::new(
            0..portal::BOARD_ENDPOINT_COUNT,
            outcome_sender,
        ));
        let mut client = TestClient::connect(address).await.unwrap();
        let (status, _) = client
            .request(
                "/board/v1/endpoint/00/post",
                Bytes::from(vec![0x5a; portal::BOARD_PACKET_BYTES - 1]),
            )
            .await
            .unwrap();
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(outcome_receiver.try_recv().is_err());
        server.abort();
    }

    #[test]
    fn board_sources_have_no_production_output_macros() {
        let server_source =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap();
        let reference_source = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../portal-board-reference/src/main.rs"),
        )
        .unwrap();
        for source in [
            server_source
                .split_once("#[cfg(test)]")
                .map_or("", |(production, _)| production),
            reference_source.as_str(),
        ] {
            for macro_name in ["println!", "eprintln!", "print!", "eprint!", "dbg!"] {
                assert!(!source.contains(macro_name), "found {macro_name}");
            }
        }
    }

    fn tunnel_profiles() -> (
        Arc<portal::PortalTrustProfile>,
        Arc<portal::PortalTrustProfile>,
        portal::GrantSelector,
    ) {
        let root = portal::mint::mint_root().unwrap();
        let endpoint = portal::mint::mint_portal(&root).unwrap();
        let operator = portal::mint::mint_portal(&root).unwrap();
        let endpoint_digest = endpoint.identity_certificate_digest();
        let operator_digest = operator.identity_certificate_digest();
        let grant = ChannelGrant::new(
            "portal-e2e",
            "portal.e2e.v1",
            [0x5a; portal::PORTAL_CHANNEL_KEY_LENGTH],
            1,
            operator_digest,
            endpoint_digest,
        )
        .unwrap();
        let selector = grant.selector_for_policy();
        let endpoint_peer = PeerPolicy::new(
            "endpoint.test",
            endpoint_digest,
            endpoint.discovery_encryption_public_key(),
            endpoint.discovery_verification_public_key(),
            vec![selector.clone()],
        )
        .unwrap();
        let operator_peer = PeerPolicy::new(
            "endpoint.test",
            endpoint_digest,
            endpoint.discovery_encryption_public_key(),
            endpoint.discovery_verification_public_key(),
            vec![selector.clone()],
        )
        .unwrap();
        let endpoint_operator = OperatorPolicy::new(
            operator_digest,
            "operator.test",
            operator.discovery_encryption_public_key(),
            operator.discovery_verification_public_key(),
            vec![selector.clone()],
        )
        .unwrap();
        let operator_operator = OperatorPolicy::new(
            operator_digest,
            "operator.test",
            operator.discovery_encryption_public_key(),
            operator.discovery_verification_public_key(),
            vec![selector.clone()],
        )
        .unwrap();
        let endpoint_profile = endpoint
            .profile_builder("endpoint.test")
            .unwrap()
            .clock(Arc::new(portal::SystemClock))
            .peer_policy(endpoint_peer)
            .operator_policy(endpoint_operator)
            .channel_grant(grant.clone())
            .build()
            .unwrap();
        let operator_profile = operator
            .profile_builder("operator.test")
            .unwrap()
            .clock(Arc::new(portal::SystemClock))
            .peer_policy(operator_peer)
            .operator_policy(operator_operator)
            .channel_grant(grant)
            .build()
            .unwrap();
        (endpoint_profile, operator_profile, selector)
    }

    #[tokio::test]
    async fn portal_discovers_and_tunnels_through_the_well_known_board() {
        let (outcome_sender, mut outcome_receiver) = mpsc::unbounded_channel();
        let observed_packets = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (board_address, board_server) = spawn_board_server(ObservingBoard::with_packets(
            0..portal::BOARD_ENDPOINT_COUNT,
            outcome_sender,
            observed_packets.clone(),
        ));
        let board_config =
            portal::BoardConfig::well_known_host_at("127.0.0.1", board_address.port()).unwrap();
        let channel = portal::PortalChannel::new(
            "portal-e2e",
            "portal.e2e.v1",
            [0x5a; portal::PORTAL_CHANNEL_KEY_LENGTH],
            1,
        )
        .unwrap();

        let (endpoint_profile, operator_profile, selector) = tunnel_profiles();
        let endpoint_der = endpoint_profile.identity_certificate_der().to_vec();
        let endpoint = portal::PortalListener::bind(
            endpoint_profile.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let tunnel_address = endpoint.local_addr().unwrap();
        let rendezvous = portal::RendezvousContext::new_with_nonce(
            tunnel_address.to_string(),
            "endpoint.test",
            [0x44; 32],
        )
        .unwrap();
        let mut server_session = portal::PortalSession::new(
            portal::BoardRendezvousProvider::from_config(&board_config, endpoint_profile.clone())
                .unwrap(),
            channel.clone(),
            endpoint_profile,
            selector.clone(),
        )
        .unwrap();
        server_session.announce(rendezvous.clone()).await.unwrap();
        assert_eq!(server_session.state(), PortalSessionState::Announced);
        for (_, successful) in collect_publication_outcomes(&mut outcome_receiver).await {
            assert!(successful);
        }
        let observed_packets = observed_packets
            .lock()
            .expect("packet observation lock")
            .clone();
        assert!(!observed_packets.is_empty());
        assert!(observed_packets.iter().all(|packet| {
            packet.len() == portal::BOARD_PACKET_BYTES
                && packet.starts_with(b"PDP2")
                && !packet
                    .windows(endpoint_der.len())
                    .any(|window| window == endpoint_der.as_slice())
        }));

        let server_task = tokio::spawn(async move {
            let incoming = endpoint
                .accept()
                .await
                .map_err(|error| format!("tunnel connection failed: {error}"))?;
            server_session
                .accept(incoming)
                .await
                .map_err(|error| error.to_string())?;
            let Some(mut request) = server_session
                .next_request()
                .await
                .map_err(|error| error.to_string())?
            else {
                return Err("tunnel closed before the action request".to_owned());
            };
            let body = portal::collect_server_body(&mut request.stream)
                .await
                .map_err(|error| format!("action body failed: {error:?}"))?;
            server_session
                .close()
                .await
                .map_err(|error| error.to_string())?;
            Ok::<_, String>(body)
        });

        let mut client_session = portal::PortalSession::new(
            portal::BoardRendezvousProvider::from_config(&board_config, operator_profile.clone())
                .unwrap(),
            channel,
            operator_profile,
            selector,
        )
        .unwrap();
        let discovered = client_session.discover().await.unwrap();
        assert_eq!(discovered.address(), rendezvous.address());
        client_session.connect(discovered).await.unwrap();

        let agreement = client_session.agreement().unwrap();
        let action_window = agreement.action_window().unwrap();
        let action = ActionValidity::new(
            "e2e-action",
            1,
            client_session.session_nonce().unwrap(),
            action_window.earliest_millis(),
            action_window.latest_millis(),
        )
        .unwrap();
        let session_proof = client_session.action_proof_hex(&action).unwrap();
        let request = Request::builder()
            .method(Method::POST)
            .uri("https://endpoint.test/portal.e2e/action")
            .header(portal::SESSION_PROOF_HEADER, session_proof)
            .header(portal::ACTION_ID_HEADER, action.action_id())
            .header(
                portal::ACTION_SEQUENCE_HEADER,
                action.sequence().to_string(),
            )
            .header(
                portal::ACTION_NOT_BEFORE_HEADER,
                action.not_before_millis().to_string(),
            )
            .header(
                portal::ACTION_EXPIRES_HEADER,
                action.expires_at_millis().to_string(),
            )
            .body(())
            .unwrap();
        let mut stream = client_session.send_request(request).await.unwrap();
        stream
            .send_data(Bytes::from_static(b"portal-e2e-payload"))
            .await
            .unwrap();
        stream.finish().await.unwrap();

        let body = server_task.await.unwrap().unwrap();
        assert_eq!(body, b"portal-e2e-payload");
        client_session.close().await.unwrap();
        board_server.abort();
    }
}
