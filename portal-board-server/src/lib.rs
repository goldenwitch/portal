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
use portal::{
    encode_snapshot, Board, BoardEndpoint, BoardEndpointSnapshot, BoardError, BoardPacket,
    BoardSlotRecord, SlotSelector, SystemSlotSelector, BOARD_PACKET_BYTES, BOARD_SLOT_COUNT,
};
use rcgen::generate_simple_self_signed;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::sync::Mutex;

const BOARD_ALPN: &[u8] = b"h3";
const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

pub type ServerError = Box<dyn Error + Send + Sync>;

pub async fn run(listen: SocketAddr, assigned_endpoint: BoardEndpoint) -> Result<(), ServerError> {
    let endpoint = Endpoint::server(server_config()?, listen)?;
    serve_with_endpoint(
        endpoint,
        ReferencePostbox::new(assigned_endpoint),
        Some(assigned_endpoint),
    )
    .await
}

#[cfg(test)]
async fn serve<B>(endpoint: Endpoint, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    serve_with_endpoint(endpoint, board, None).await
}

async fn serve_with_endpoint<B>(
    endpoint: Endpoint,
    board: B,
    assigned_endpoint: Option<BoardEndpoint>,
) -> Result<(), ServerError>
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
            let _ = serve_connection(connection, state, assigned_endpoint).await;
        });
    }
    Ok(())
}

async fn serve_connection<B>(
    connection: quinn::Connection,
    state: Arc<Mutex<B>>,
    assigned_endpoint: Option<BoardEndpoint>,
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
            let _ = handle_request(request, &mut stream, state, assigned_endpoint).await;
        });
    }
    Ok(())
}

async fn handle_request<B, S>(
    request: Request<()>,
    stream: &mut h3::server::RequestStream<S, Bytes>,
    state: Arc<Mutex<B>>,
    assigned_endpoint: Option<BoardEndpoint>,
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
    if assigned_endpoint.is_some_and(|assigned| assigned != endpoint) {
        return send_response(stream, StatusCode::BAD_REQUEST, None).await;
    }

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

struct ReferencePostbox {
    endpoint: BoardEndpoint,
    slots: [Option<BoardSlotRecord>; BOARD_SLOT_COUNT],
    selector: SystemSlotSelector,
    next_revision: u64,
}

impl ReferencePostbox {
    fn new(endpoint: BoardEndpoint) -> Self {
        Self {
            endpoint,
            slots: std::array::from_fn(|_| None),
            selector: SystemSlotSelector,
            next_revision: 0,
        }
    }

    fn snapshot(&self) -> BoardEndpointSnapshot {
        BoardEndpointSnapshot::new(
            self.endpoint,
            self.slots.iter().filter_map(Clone::clone).collect(),
        )
        .expect("reference postbox slots are valid")
    }
}

impl Board for ReferencePostbox {
    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<usize, BoardError> {
        if endpoint != self.endpoint {
            return Err(BoardError::EndpointMismatch {
                actual: endpoint.index(),
                expected: self.endpoint.index(),
            });
        }
        if packet.as_bytes().len() != BOARD_PACKET_BYTES {
            return Err(BoardError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: BOARD_PACKET_BYTES,
            });
        }
        let slot = self.selector.choose_slot()?;
        self.next_revision = self.next_revision.saturating_add(1);
        self.slots[slot] = Some(BoardSlotRecord::new(slot, self.next_revision, packet)?);
        Ok(slot)
    }

    fn read(&self, endpoint: BoardEndpoint) -> BoardEndpointSnapshot {
        if endpoint == self.endpoint {
            self.snapshot()
        } else {
            BoardEndpointSnapshot::new(endpoint, Vec::new()).expect("valid endpoint")
        }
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
    use std::{collections::HashSet, future::poll_fn, sync::Arc};

    use super::*;
    use h3::error::ConnectionError;
    use h3_quinn::{
        quinn::{self, crypto::rustls::QuicClientConfig, Endpoint},
        Connection as H3Connection, OpenStreams,
    };
    use portal::{
        Board, BoardEndpoint, BoardEndpointSnapshot, BoardError, BoardPacket, InMemoryBoard,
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
            self.request_with_method(Method::POST, path, body).await
        }

        async fn request_with_method(
            &mut self,
            method: Method,
            path: &str,
            body: Bytes,
        ) -> Result<(StatusCode, Vec<u8>), ServerError> {
            let request = Request::builder()
                .method(method)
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
            let result = self.board.post(endpoint, packet);
            let _ = self.outcomes.send((endpoint_index, result.is_ok()));
            result
        }

        fn read(&self, endpoint: BoardEndpoint) -> BoardEndpointSnapshot {
            self.board.read(endpoint)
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

    #[tokio::test]
    async fn board_rejects_other_paths_and_methods() {
        let (address, server) = spawn_board_server(InMemoryBoard::new());
        let mut client = TestClient::connect(address).await.unwrap();

        let (status, _) = client
            .request_with_method(Method::GET, "/board/v1/endpoint/00/read", Bytes::new())
            .await
            .unwrap();
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

        let (status, _) = client
            .request("/board/v1/endpoint/00/delete", Bytes::new())
            .await
            .unwrap();
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

        let (status, _) = client
            .request("/not-a-board-path", Bytes::new())
            .await
            .unwrap();
        assert_eq!(status, StatusCode::BAD_REQUEST);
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
}
