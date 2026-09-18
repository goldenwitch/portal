#![forbid(unsafe_code)]

use std::{error::Error, fs, net::SocketAddr, path::PathBuf, sync::Arc};

use bytes::{Buf, Bytes};
use clap::Parser;
use h3::error::StreamError;
use h3_quinn::quinn::{self, crypto::rustls::QuicServerConfig};
use http::{header::CONTENT_TYPE, Method, Response, StatusCode};
use portal_board::{BoardEndpoint, BoardEndpointSnapshot, BoardPacket, InMemoryBoard};
use prost::Message;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::sync::Mutex;

const ALPN: &[u8] = b"h3";
const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

type ServerError = Box<dyn Error + Send + Sync>;

#[derive(Debug, Parser)]
#[command(name = "portal-board-server")]
struct Arguments {
    #[arg(value_name = "ADDRESS", default_value = "0.0.0.0:4646")]
    listen: SocketAddr,
    #[arg(
        value_name = "CERTIFICATE",
        default_value = "target/portal-board/server.der"
    )]
    certificate: PathBuf,
}

#[tokio::main]
async fn main() -> Result<(), ServerError> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "Rustls crypto provider was already installed")?;
    let arguments = Arguments::parse();
    run(arguments.listen, &arguments.certificate).await
}

async fn run(listen: SocketAddr, certificate_path: &PathBuf) -> Result<(), ServerError> {
    let (server_config, certificate) = server_config()?;
    if let Some(parent) = certificate_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(certificate_path, certificate.as_ref())?;

    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    let state = Arc::new(Mutex::new(InMemoryBoard::new()));
    println!("portal board listening on {listen}");
    println!("board certificate: {}", certificate_path.display());

    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = serve_connection(incoming, state).await {
                eprintln!("board connection failed: {error}");
            }
        });
    }

    endpoint.wait_idle().await;
    Ok(())
}

async fn serve_connection(
    incoming: quinn::Incoming,
    state: Arc<Mutex<InMemoryBoard>>,
) -> Result<(), ServerError> {
    let connection = incoming.await?;
    let mut h3_connection =
        h3::server::Connection::new(h3_quinn::Connection::new(connection)).await?;
    loop {
        match h3_connection.accept().await {
            Ok(Some(resolver)) => handle_request(resolver, state.clone()).await?,
            Ok(None) => break,
            Err(error) if error.is_h3_no_error() => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn handle_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    state: Arc<Mutex<InMemoryBoard>>,
) -> Result<(), ServerError>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    if request.method() != Method::POST {
        send_response(&mut stream, StatusCode::METHOD_NOT_ALLOWED, None).await?;
        return Ok(());
    }

    let suffix = request
        .uri()
        .path()
        .strip_prefix(BOARD_PATH_PREFIX)
        .ok_or("invalid board endpoint path")?;
    let (index_text, operation) = suffix
        .split_once('/')
        .ok_or("invalid board endpoint operation")?;
    let index = index_text.parse::<usize>()?;
    let Some(endpoint) = BoardEndpoint::from_index(index) else {
        send_response(&mut stream, StatusCode::BAD_REQUEST, None).await?;
        return Ok(());
    };

    match operation {
        "post" => {
            let body = collect_body(&mut stream).await?;
            let status = match state.lock().await.post(endpoint, BoardPacket::new(body)) {
                Ok(_) => StatusCode::NO_CONTENT,
                Err(_) => StatusCode::PAYLOAD_TOO_LARGE,
            };
            send_response(&mut stream, status, None).await?;
        }
        "read" => {
            let snapshot = state.lock().await.read(endpoint);
            send_response(
                &mut stream,
                if snapshot.is_empty() {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::OK
                },
                (!snapshot.is_empty()).then(|| encode_snapshot(&snapshot)),
            )
            .await?;
        }
        _ => send_response(&mut stream, StatusCode::METHOD_NOT_ALLOWED, None).await?,
    }

    Ok(())
}

#[derive(Clone, PartialEq, Message)]
struct SnapshotMessage {
    #[prost(message, repeated, tag = "1")]
    slots: Vec<SlotMessage>,
}

#[derive(Clone, PartialEq, Message)]
struct SlotMessage {
    #[prost(uint32, tag = "1")]
    slot: u32,
    #[prost(uint64, tag = "2")]
    revision: u64,
    #[prost(bytes, tag = "3")]
    packet: Vec<u8>,
}

fn encode_snapshot(snapshot: &BoardEndpointSnapshot) -> Vec<u8> {
    SnapshotMessage {
        slots: snapshot
            .slots()
            .iter()
            .map(|slot| SlotMessage {
                slot: slot.slot() as u32,
                revision: slot.revision(),
                packet: slot.packet().as_bytes().to_vec(),
            })
            .collect(),
    }
    .encode_to_vec()
}

async fn collect_body<S>(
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

async fn send_response<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    status: StatusCode,
    body: Option<Vec<u8>>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    let mut response = Response::new(());
    *response.status_mut() = status;
    if body.is_some() {
        response
            .headers_mut()
            .insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
    }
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

fn server_config() -> Result<(quinn::ServerConfig, CertificateDer<'static>), ServerError> {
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
