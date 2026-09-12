#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use bytes::{Buf, Bytes};
use h3::error::{ConnectionError, StreamError};
use h3_quinn::quinn::{self, crypto::rustls::QuicServerConfig};
use http::{
    header::{HeaderMap, HeaderValue, CONTENT_TYPE},
    Request, Response, StatusCode,
};
use portal::{BoardMovement, Portal, RendezvousContext, RendezvousProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

mod board;
mod protocol;
mod rendezvous;

use board::{run_board, BoardConfig, BoardRendezvousProvider};
use protocol::{PingProfile, PingRequest, PingResponse};
use rendezvous::LoopbackRendezvous;

const ALPN: &[u8] = b"h3";
const DEFAULT_LISTEN: &str = "127.0.0.1:4545";
const DEFAULT_CERT_PATH: &str = "target/portal-desktop/server.der";
const DEFAULT_BOARD_LISTEN: &str = "127.0.0.1:4646";
const DEFAULT_BOARD_CERT_PATH: &str = "target/portal-desktop/board.der";
const SERVICE_PATH: &str = "https://localhost/portal.v1.Portal/Ping";

pub enum Command {
    Board {
        listen: SocketAddr,
        cert_path: PathBuf,
    },
    Endpoint {
        listen: SocketAddr,
        cert_path: PathBuf,
        board: Option<BoardConfig>,
    },
    Operator {
        connect: SocketAddr,
        cert_path: PathBuf,
        board: Option<BoardConfig>,
    },
}

pub fn parse_command() -> Result<Command, Box<dyn Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let role = args
        .next()
        .ok_or("role is required: endpoint or operator")?;

    if role == "board" {
        let address = args
            .next()
            .unwrap_or_else(|| DEFAULT_BOARD_LISTEN.to_owned())
            .parse()?;
        let cert_path = PathBuf::from(
            args.next()
                .unwrap_or_else(|| DEFAULT_BOARD_CERT_PATH.to_owned()),
        );
        if args.next().is_some() {
            return Err("usage: portal-desktop board [address] [certificate]".into());
        }
        return Ok(Command::Board {
            listen: address,
            cert_path,
        });
    }

    let address = args
        .next()
        .unwrap_or_else(|| DEFAULT_LISTEN.to_owned())
        .parse()?;
    let cert_path = PathBuf::from(args.next().unwrap_or_else(|| DEFAULT_CERT_PATH.to_owned()));
    let board = args
        .next()
        .map(|value| value.parse())
        .transpose()?
        .map(|address| {
            BoardConfig::new(
                address,
                args.next()
                    .unwrap_or_else(|| DEFAULT_BOARD_CERT_PATH.to_owned()),
            )
        });

    if args.next().is_some() {
        return Err("usage: portal-desktop <endpoint|operator> [address] [certificate] [board-address] [board-certificate]".into());
    }

    match role.as_str() {
        "endpoint" => Ok(Command::Endpoint {
            listen: address,
            cert_path,
            board,
        }),
        "operator" => Ok(Command::Operator {
            connect: address,
            cert_path,
            board,
        }),
        _ => Err("role must be endpoint or operator".into()),
    }
}

pub async fn run(command: Command) -> Result<(), Box<dyn Error + Send + Sync>> {
    match command {
        Command::Board { listen, cert_path } => run_board(listen, &cert_path).await,
        Command::Endpoint {
            listen,
            cert_path,
            board,
        } => run_endpoint(listen, &cert_path, board).await,
        Command::Operator {
            connect,
            cert_path,
            board,
        } => run_operator(connect, &cert_path, board).await,
    }
}

async fn run_endpoint(
    listen: SocketAddr,
    cert_path: &Path,
    board: Option<BoardConfig>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let portal = Portal::new();
    let (server_config, certificate) = server_config()?;
    write_certificate(cert_path, &certificate)?;
    let rendezvous = RendezvousContext::new(
        listen.to_string(),
        "localhost",
        certificate.as_ref().to_vec(),
    )?;
    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    if let Some(board) = board {
        let mut provider = BoardRendezvousProvider::from_config(&board)?;
        provider.publish(&rendezvous).await?;
        println!("endpoint published rendezvous to board");
    }
    let session = BoardMovement::new()
        .negotiate(rendezvous)
        .begin_tunnel()
        .bind(PingProfile::new()?);
    println!("portal endpoint phase: {:?}", portal.phase());
    println!("endpoint protocol: {}", session.hint().identifier());
    println!("endpoint rendezvous: {}", session.rendezvous().address());
    println!("endpoint listening on {listen}");
    println!("endpoint certificate: {}", cert_path.display());

    let incoming = endpoint.accept().await.ok_or("endpoint closed")?;
    let connection = incoming.await?;
    println!("endpoint accepted {}", connection.remote_address());

    let mut h3_connection =
        h3::server::Connection::new(h3_quinn::Connection::new(connection)).await?;
    let Some(resolver) = h3_connection.accept().await? else {
        return Err("HTTP/3 connection closed before the request".into());
    };

    handle_request(resolver).await?;
    endpoint.wait_idle().await;
    Ok(())
}

async fn handle_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    let request_body = collect_server_body(&mut stream).await?;
    let request_message = PingRequest::decode_grpc_frame(&request_body)
        .map_err(|error| format!("invalid Ping request: {error:?}"))?;
    let response_message =
        PingResponse::new(format!("endpoint received: {}", request_message.message()));

    let response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/grpc")
        .body(())?;
    stream.send_response(response).await?;
    stream
        .send_data(Bytes::from(response_message.encode_grpc_frame()))
        .await?;

    let mut trailers = HeaderMap::new();
    trailers.insert("grpc-status", HeaderValue::from_static("0"));
    stream.send_trailers(trailers).await?;
    stream.finish().await?;
    println!(
        "endpoint served {} {}",
        request.method(),
        request.uri().path()
    );
    Ok(())
}

async fn run_operator(
    connect: SocketAddr,
    cert_path: &Path,
    board: Option<BoardConfig>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let portal = Portal::new();
    let rendezvous = match board {
        Some(board) => {
            let mut provider = BoardRendezvousProvider::from_config(&board)?;
            provider.resolve().await?
        }
        None => LoopbackRendezvous::new(connect, cert_path).resolve()?,
    };
    let session = BoardMovement::new()
        .negotiate(rendezvous.clone())
        .begin_tunnel()
        .bind(PingProfile::new()?);
    let client_config = client_config(&rendezvous)?;
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse()?)?;
    endpoint.set_default_client_config(client_config);

    let connection = endpoint.connect(connect, rendezvous.server_name())?.await?;
    println!("portal operator phase: {:?}", portal.phase());
    println!("operator protocol: {}", session.hint().identifier());
    println!("operator rendezvous: {}", session.rendezvous().address());
    println!("operator connected to {}", connection.remote_address());
    let h3_connection = h3_quinn::Connection::new(connection);
    let (mut driver, mut send_request) = h3::client::new(h3_connection).await?;

    let drive = async move {
        Err::<(), ConnectionError>(std::future::poll_fn(|context| driver.poll_close(context)).await)
    };
    let request = async move {
        let request = Request::builder()
            .method("POST")
            .uri(SERVICE_PATH)
            .header(CONTENT_TYPE, "application/grpc")
            .body(())?;
        let mut stream = send_request.send_request(request).await?;
        let request_message = PingRequest::new("hello from operator");
        stream
            .send_data(Bytes::from(request_message.encode_grpc_frame()))
            .await?;
        stream.finish().await?;

        let response = stream.recv_response().await?;
        if response.status() != StatusCode::OK {
            return Err(format!("unexpected HTTP/3 status: {}", response.status()).into());
        }
        let response_body = collect_client_body(&mut stream).await?;
        let response_message = PingResponse::decode_grpc_frame(&response_body)
            .map_err(|error| format!("invalid Ping response: {error:?}"))?;
        let trailers = stream
            .recv_trailers()
            .await?
            .ok_or("missing gRPC trailers")?;
        if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
            return Err("gRPC status was not successful".into());
        }
        println!("operator received: {}", response_message.message());
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    };

    let (request_result, drive_result) = tokio::join!(request, drive);
    request_result?;
    match drive_result {
        Ok(()) => {}
        Err(error) if error.is_h3_no_error() => {}
        Err(error) => return Err(error.into()),
    }
    endpoint.wait_idle().await;
    Ok(())
}

fn server_config(
) -> Result<(quinn::ServerConfig, CertificateDer<'static>), Box<dyn Error + Send + Sync>> {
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

fn client_config(
    rendezvous: &RendezvousContext,
) -> Result<quinn::ClientConfig, Box<dyn Error + Send + Sync>> {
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

fn write_certificate(
    path: &Path,
    certificate: &CertificateDer<'_>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, certificate.as_ref())?;
    Ok(())
}

async fn collect_server_body<S>(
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

async fn collect_client_body<S>(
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
