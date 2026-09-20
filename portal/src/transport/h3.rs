use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant as StdInstant},
};

use super::{
    decode_snapshot, parse_source_bindings, wildcard_bind_for, BoardAddressAttempt,
    BoardAddressFamily, BoardAddressOutcome, BoardError, BoardNetworkRestriction,
    BoardNodeIdentity, BoardServerTarget, BOARD_REQUEST_TIMEOUT,
};
use crate::{BoardEndpoint, BoardEndpointSnapshot, BoardPacket};
use bytes::{Buf, Bytes};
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
use tokio::time::{timeout, Instant};

const BOARD_ALPN: &[u8] = b"h3";

#[derive(Clone)]
pub(super) struct HttpBoardTransport {
    servers: Vec<BoardServerTarget>,
    pub(super) source_file: Option<PathBuf>,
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
    pub(super) fn new(servers: Vec<BoardServerTarget>) -> Self {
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

    pub(super) async fn post_from_source(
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

    pub(super) fn source_bindings(&self) -> Vec<Option<SocketAddr>> {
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

pub(super) fn server_name_for_address(address: &str) -> String {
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

pub(super) const BOARD_IP_SNI: &str = "board.invalid";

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
