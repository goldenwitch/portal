use std::{
    error::Error,
    net::SocketAddr,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use bytes::{Buf, Bytes};
use h3::error::{ConnectionError, StreamError};
use h3_quinn::{
    quinn::{self, crypto::rustls::QuicServerConfig},
    BidiStream, Connection as H3Connection, OpenStreams,
};
use http::{header::HeaderMap, Request, Response, StatusCode};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::task::JoinHandle;

use crate::{
    ActionValidity, ClockRole, PortalChannel, RendezvousContext, TimeAgreementError,
    WakeTimeAgreement,
};

pub const SESSION_PROOF_HEADER: &str = "portal-session-proof";
pub const TIME_PATH: &str = "/portal.v1.Portal/Time";
pub const TIME_CONFIRM_PATH: &str = "/portal.v1.Portal/Time/Confirm";
pub const TIME_OPERATOR_SENT_HEADER: &str = "portal-time-operator-sent-ms";
pub const TIME_ENDPOINT_RECEIVED_HEADER: &str = "portal-time-endpoint-received-ms";
pub const TIME_ENDPOINT_SENT_HEADER: &str = "portal-time-endpoint-sent-ms";
pub const TIME_OPERATOR_RECEIVED_HEADER: &str = "portal-time-operator-received-ms";
pub const ACTION_ID_HEADER: &str = "portal-action-id";
pub const ACTION_SEQUENCE_HEADER: &str = "portal-action-sequence";
pub const ACTION_NOT_BEFORE_HEADER: &str = "portal-action-not-before-ms";
pub const ACTION_EXPIRES_HEADER: &str = "portal-action-expires-ms";
pub const DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS: u64 = 250;
pub const DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS: u64 = 30_000;
const ALPN: &[u8] = b"h3";

pub type TunnelError = Box<dyn Error + Send + Sync>;
pub type ServerRequestStream = h3::server::RequestStream<BidiStream<Bytes>, Bytes>;
pub type ClientRequestStream = h3::client::RequestStream<BidiStream<Bytes>, Bytes>;

fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub fn server_config() -> Result<(quinn::ServerConfig, CertificateDer<'static>), TunnelError> {
    install_crypto_provider();
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let certificate = certified.cert.der().clone();
    let private_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        certified.signing_key.serialize_der(),
    ));
    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], private_key)?;
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    let server_config =
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls_config)?));
    Ok((server_config, certificate))
}

pub fn client_config(rendezvous: &RendezvousContext) -> Result<quinn::ClientConfig, TunnelError> {
    install_crypto_provider();
    let certificate = CertificateDer::from(rendezvous.certificate_der().to_owned());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate)?;
    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)?,
    )))
}

pub async fn collect_server_body<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, StreamError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await? {
        body.extend_from_slice(chunk.chunk());
    }
    Ok(body)
}

pub async fn collect_client_body<S>(
    stream: &mut h3::client::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, StreamError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await? {
        body.extend_from_slice(chunk.chunk());
    }
    Ok(body)
}

pub struct PortalServerSession {
    connection: h3::server::Connection<H3Connection, Bytes>,
    channel: PortalChannel,
    session_nonce: Vec<u8>,
    agreement: WakeTimeAgreement,
}

pub struct PortalServerRequest {
    pub request: Request<()>,
    pub stream: ServerRequestStream,
    pub action: ActionValidity,
}

impl PortalServerSession {
    pub async fn accept(
        connection: quinn::Connection,
        channel: PortalChannel,
        session_nonce: impl AsRef<[u8]>,
    ) -> Result<Self, TunnelError> {
        let session_nonce = session_nonce.as_ref();
        if session_nonce.len() != 32 {
            return Err("Portal tunnel session nonce must be 32 bytes".into());
        }
        let session_nonce = session_nonce.to_vec();
        let mut connection = h3::server::Connection::new(H3Connection::new(connection)).await?;
        let Some(resolver) = connection.accept().await? else {
            return Err("HTTP/3 connection closed before time negotiation".into());
        };
        let (request, mut stream) = resolver.resolve_request().await?;
        if request.uri().path() != TIME_PATH {
            return Err("first tunnel request must negotiate time".into());
        }
        require_operator_proof(request.headers(), &channel, &session_nonce)?;
        let endpoint_received = unix_millis()?;
        let endpoint_sent = unix_millis()?;
        let response = Response::builder()
            .status(StatusCode::OK)
            .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
            .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(&session_nonce, "endpoint"),
            )
            .body(())?;
        stream.send_response(response).await?;
        finish_server_stream(&mut stream).await?;

        let Some(resolver) = connection.accept().await? else {
            return Err("HTTP/3 connection closed before time confirmation".into());
        };
        let (request, mut stream) = resolver.resolve_request().await?;
        if request.uri().path() != TIME_CONFIRM_PATH {
            return Err("second tunnel request must confirm time".into());
        }
        require_operator_proof(request.headers(), &channel, &session_nonce)?;
        let operator_sent = header_i64(request.headers(), TIME_OPERATOR_SENT_HEADER)?;
        let provided_endpoint_received =
            header_i64(request.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
        let provided_endpoint_sent = header_i64(request.headers(), TIME_ENDPOINT_SENT_HEADER)?;
        let operator_received = header_i64(request.headers(), TIME_OPERATOR_RECEIVED_HEADER)?;
        if provided_endpoint_received != endpoint_received
            || provided_endpoint_sent != endpoint_sent
        {
            return Err("operator time confirmation did not match the time response".into());
        }
        let agreement = WakeTimeAgreement::negotiate(
            &session_nonce,
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS,
            DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS,
        )?;
        stream
            .send_response(Response::builder().status(StatusCode::OK).body(())?)
            .await?;
        finish_server_stream(&mut stream).await?;
        Ok(Self {
            connection,
            channel,
            session_nonce,
            agreement,
        })
    }

    pub fn agreement(&self) -> &WakeTimeAgreement {
        &self.agreement
    }

    pub fn session_nonce(&self) -> &[u8] {
        &self.session_nonce
    }

    pub fn channel(&self) -> &PortalChannel {
        &self.channel
    }

    pub async fn next_request(&mut self) -> Result<Option<PortalServerRequest>, TunnelError> {
        let resolver = match self.connection.accept().await {
            Ok(Some(resolver)) => resolver,
            Ok(None) => return Ok(None),
            Err(error) if error.is_h3_no_error() => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let (request, stream) = resolver.resolve_request().await?;
        require_operator_proof(request.headers(), &self.channel, &self.session_nonce)?;
        let action = ActionValidity::new(
            header_text(request.headers(), ACTION_ID_HEADER)?,
            header_u64(request.headers(), ACTION_SEQUENCE_HEADER)?,
            &self.session_nonce,
            header_i64(request.headers(), ACTION_NOT_BEFORE_HEADER)?,
            header_i64(request.headers(), ACTION_EXPIRES_HEADER)?,
        )?;
        let now = unix_millis()?;
        self.agreement
            .accepts_action(&action, ClockRole::Endpoint, now)
            .map_err(|error| format_action_error(error, &self.agreement, now))?;
        Ok(Some(PortalServerRequest {
            request,
            stream,
            action,
        }))
    }
}

pub struct PortalClientSession {
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    send_request: h3::client::SendRequest<OpenStreams, Bytes>,
    driver: JoinHandle<Result<(), ConnectionError>>,
    agreement: WakeTimeAgreement,
    channel: PortalChannel,
    session_nonce: Vec<u8>,
}

struct DriverGuard(Option<JoinHandle<Result<(), ConnectionError>>>);

impl Drop for DriverGuard {
    fn drop(&mut self) {
        if let Some(driver) = self.0.take() {
            driver.abort();
        }
    }
}

impl PortalClientSession {
    pub async fn connect(
        rendezvous: &RendezvousContext,
        channel: PortalChannel,
    ) -> Result<Self, TunnelError> {
        let connect: SocketAddr = rendezvous.address().parse()?;
        let local_bind = if connect.is_ipv4() {
            SocketAddr::from(([0, 0, 0, 0], 0))
        } else {
            SocketAddr::from(([0; 8], 0))
        };
        let mut endpoint = quinn::Endpoint::client(local_bind)?;
        endpoint.set_default_client_config(client_config(rendezvous)?);
        let connection = endpoint
            .connect(connect, rendezvous.server_name())?
            .await
            .map_err(|error| {
                format!(
                    "Portal QUIC connect to {} (server_name={}) failed: {error:?}",
                    connect,
                    rendezvous.server_name()
                )
            })?;
        let h3_connection = H3Connection::new(connection.clone());
        let (mut driver, mut send_request) = h3::client::new(h3_connection).await?;
        let mut driver = DriverGuard(Some(tokio::spawn(async move {
            Err::<(), ConnectionError>(
                std::future::poll_fn(|context| driver.poll_close(context)).await,
            )
        })));
        let session_nonce = rendezvous.session_nonce().to_vec();
        let operator_sent = unix_millis()?;
        let request = Request::builder()
            .method("POST")
            .uri(format!("https://localhost{TIME_PATH}"))
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(&session_nonce, "operator"),
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .body(())?;
        let mut stream = send_request.send_request(request).await?;
        stream.finish().await?;
        let response = stream.recv_response().await?;
        if response.status() != StatusCode::OK {
            return Err(format!("unexpected time response status: {}", response.status()).into());
        }
        let endpoint_received = header_i64(response.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
        let endpoint_sent = header_i64(response.headers(), TIME_ENDPOINT_SENT_HEADER)?;
        let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
        if endpoint_proof != channel.session_proof_hex(&session_nonce, "endpoint") {
            return Err("endpoint time proof was invalid".into());
        }
        let operator_received = unix_millis()?;
        let agreement = WakeTimeAgreement::negotiate(
            &session_nonce,
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS,
            DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS,
        )?;
        let request = Request::builder()
            .method("POST")
            .uri(format!("https://localhost{TIME_CONFIRM_PATH}"))
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(&session_nonce, "operator"),
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
            .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
            .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
            .body(())?;
        let mut stream = send_request.send_request(request).await?;
        stream.finish().await?;
        let response = stream.recv_response().await?;
        if response.status() != StatusCode::OK {
            return Err(
                format!("unexpected time confirmation status: {}", response.status()).into(),
            );
        }
        let driver = driver.0.take().expect("driver guard still owns the driver");
        Ok(Self {
            endpoint,
            connection,
            send_request,
            driver,
            agreement,
            channel,
            session_nonce,
        })
    }

    pub fn agreement(&self) -> &WakeTimeAgreement {
        &self.agreement
    }

    pub fn channel(&self) -> &PortalChannel {
        &self.channel
    }

    pub fn session_nonce(&self) -> &[u8] {
        &self.session_nonce
    }

    pub async fn send_request(
        &mut self,
        request: Request<()>,
    ) -> Result<ClientRequestStream, StreamError> {
        self.send_request.send_request(request).await
    }

    pub async fn finish(self) -> Result<(), TunnelError> {
        self.connection
            .close(quinn::VarInt::from_u32(0), b"Portal session complete");
        self.driver.abort();
        let _ = self.driver.await;
        self.endpoint.wait_idle().await;
        Ok(())
    }
}

fn require_operator_proof(
    headers: &HeaderMap,
    channel: &PortalChannel,
    session_nonce: &[u8],
) -> Result<(), TunnelError> {
    let provided = header_text(headers, SESSION_PROOF_HEADER)?;
    let expected = channel.session_proof_hex(session_nonce, "operator");
    if provided != expected {
        return Err("operator session proof was invalid".into());
    }
    Ok(())
}

fn format_action_error(
    error: TimeAgreementError,
    agreement: &WakeTimeAgreement,
    now: i64,
) -> TunnelError {
    match agreement.shared_window(ClockRole::Endpoint, now) {
        Ok(window) => format!(
            "action rejected: {error}; now={now} shared={}..{} offset={} uncertainty={} valid_until={}",
            window.earliest_millis(),
            window.latest_millis(),
            agreement.endpoint_offset_millis(),
            agreement.uncertainty_millis(),
            agreement.valid_until_shared_millis()
        )
        .into(),
        Err(window_error) => format!("action rejected: {error}; window error: {window_error}").into(),
    }
}

fn unix_millis() -> Result<i64, TunnelError> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

fn header_text(headers: &HeaderMap, name: &str) -> Result<String, TunnelError> {
    Ok(headers
        .get(name)
        .ok_or_else(|| format!("missing header: {name}"))?
        .to_str()?
        .to_owned())
}

fn header_i64(headers: &HeaderMap, name: &str) -> Result<i64, TunnelError> {
    Ok(header_text(headers, name)?.parse()?)
}

fn header_u64(headers: &HeaderMap, name: &str) -> Result<u64, TunnelError> {
    Ok(header_text(headers, name)?.parse()?)
}

pub async fn finish_server_stream<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    match stream.finish().await {
        Ok(()) => Ok(()),
        Err(StreamError::RemoteTerminate { code, .. })
            if code == h3::error::Code::H3_NO_ERROR || code.value() == 0 =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}
