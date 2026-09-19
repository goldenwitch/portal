#![forbid(unsafe_code)]

use std::{convert::Infallible, error::Error, net::SocketAddr, sync::Arc};

use bytes::Bytes;
use http::{
    header::{HeaderValue, CONTENT_TYPE},
    Method, Response, StatusCode,
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::Incoming, server::conn::http1, service::service_fn, Request};
use hyper_util::rt::TokioIo;
use portal::{
    Board, BoardEndpoint, BoardEndpointSnapshot, BoardError, BoardPacket, MAX_PACKET_BYTES,
};
use tokio::{net::TcpListener, sync::Mutex};

const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

pub type ServerError = Box<dyn Error + Send + Sync>;

pub async fn run<B>(listen: SocketAddr, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    let listener = TcpListener::bind(listen).await?;
    println!("portal board listening on {listen}");
    serve(listener, board).await
}

async fn serve<B>(listener: TcpListener, board: B) -> Result<(), ServerError>
where
    B: Board,
{
    let state = Arc::new(Mutex::new(board));
    loop {
        let (stream, peer) = listener.accept().await?;
        let state = state.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| handle_request(request, state.clone()));
            if let Err(error) = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                eprintln!("board HTTP connection from {peer} failed: {error}");
            }
        });
    }
}

async fn handle_request<B>(
    request: Request<Incoming>,
    state: Arc<Mutex<B>>,
) -> Result<Response<Full<Bytes>>, Infallible>
where
    B: Board,
{
    if request.method() != Method::POST {
        return Ok(response(StatusCode::METHOD_NOT_ALLOWED, None));
    }

    let Some(suffix) = request.uri().path().strip_prefix(BOARD_PATH_PREFIX) else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };
    let Some((index_text, operation)) = suffix.split_once('/') else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };
    let Ok(index) = index_text.parse::<usize>() else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };
    let Some(endpoint) = BoardEndpoint::from_index(index) else {
        return Ok(response(StatusCode::BAD_REQUEST, None));
    };

    match operation {
        "post" => {
            let body = match Limited::new(request.into_body(), MAX_PACKET_BYTES)
                .collect()
                .await
            {
                Ok(body) => body.to_bytes(),
                Err(_) => return Ok(response(StatusCode::PAYLOAD_TOO_LARGE, None)),
            };
            let status = match state
                .lock()
                .await
                .post(endpoint, BoardPacket::new(body.to_vec()))
            {
                Ok(_) => StatusCode::NO_CONTENT,
                Err(BoardError::PacketTooLarge { .. }) => StatusCode::PAYLOAD_TOO_LARGE,
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            Ok(response(status, None))
        }
        "read" => {
            let snapshot = state.lock().await.read(endpoint);
            Ok(response(
                if snapshot.is_empty() {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::OK
                },
                (!snapshot.is_empty()).then(|| encode_snapshot(&snapshot)),
            ))
        }
        _ => Ok(response(StatusCode::METHOD_NOT_ALLOWED, None)),
    }
}

fn encode_snapshot(snapshot: &BoardEndpointSnapshot) -> Vec<u8> {
    let mut encoded = Vec::new();
    encoded.push(snapshot.slots().len() as u8);
    for slot in snapshot.slots() {
        encoded.push(slot.slot() as u8);
        encoded.extend_from_slice(&slot.revision().to_le_bytes());
        let packet = slot.packet().as_bytes();
        encoded.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        encoded.extend_from_slice(packet);
    }
    encoded
}

fn response(status: StatusCode, body: Option<Vec<u8>>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body.clone().unwrap_or_default())));
    *response.status_mut() = status;
    if body.is_some() {
        response.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, sync::Arc, time::Duration};

    use super::*;
    use http_body_util::BodyExt;
    use portal::{
        ActionValidity, Board, BoardEndpoint, BoardEndpointSnapshot, BoardError, BoardPacket,
        ChannelGrant, InMemoryBoard, OperatorPolicy, PeerPolicy, PortalSessionState,
    };
    use tokio::{net::TcpStream, sync::mpsc};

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
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let board_address = listener.local_addr().unwrap();
        let (outcome_sender, mut outcome_receiver) = mpsc::unbounded_channel();
        let board_server = tokio::spawn(serve(
            listener,
            ObservingBoard::new(successful_endpoints, outcome_sender),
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
        let rendezvous = portal::RendezvousContext::new_with_nonce(
            "127.0.0.1:4545",
            "endpoint.test",
            [0x44; 32],
        )
        .unwrap();
        let (endpoint_profile, _, selector) = tunnel_profiles();
        let mut session = portal::PortalSession::new(
            portal::BoardRendezvousProvider::from_config(&board_config).unwrap(),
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
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve(listener, InMemoryBoard::new()));

        let stream = TcpStream::connect(address).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        let driver = tokio::spawn(connection);
        let packet = Bytes::from_static(&[0x00, 0xff, 0x10, 0x80]);
        let post = Request::builder()
            .method(Method::POST)
            .uri(format!("http://{address}/board/v1/endpoint/03/post"))
            .body(Full::new(packet.clone()))
            .unwrap();
        let response = sender.send_request(post).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        response.into_body().collect().await.unwrap();

        let read = Request::builder()
            .method(Method::POST)
            .uri(format!("http://{address}/board/v1/endpoint/03/read"))
            .body(Full::new(Bytes::new()))
            .unwrap();
        let response = sender.send_request(read).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let snapshot = response.into_body().collect().await.unwrap().to_bytes();
        assert!(snapshot
            .windows(packet.len())
            .any(|window| window == packet));

        driver.abort();
        server.abort();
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
        let board_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let board_address = board_listener.local_addr().unwrap();
        let (outcome_sender, mut outcome_receiver) = mpsc::unbounded_channel();
        let observed_packets = Arc::new(std::sync::Mutex::new(Vec::new()));
        let board_server = tokio::spawn(serve(
            board_listener,
            ObservingBoard::with_packets(
                0..portal::BOARD_ENDPOINT_COUNT,
                outcome_sender,
                observed_packets.clone(),
            ),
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
            portal::BoardRendezvousProvider::from_config(&board_config).unwrap(),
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
            packet.starts_with(b"PDP2")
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
            portal::BoardRendezvousProvider::from_config(&board_config).unwrap(),
            channel,
            operator_profile,
            selector,
        )
        .unwrap();
        let discovered = client_session.discover().await.unwrap();
        assert_eq!(discovered.address(), rendezvous.address());
        client_session.connect().await.unwrap();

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
