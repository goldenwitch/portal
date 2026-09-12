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
use portal::{Config, Portal};
use prost::Message;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

const ALPN: &[u8] = b"h3";
const DEFAULT_LISTEN: &str = "127.0.0.1:4545";
const DEFAULT_CERT_PATH: &str = "target/portal-desktop/server.der";
const SERVICE_PATH: &str = "https://localhost/portal.v1.Portal/Ping";

#[derive(Clone, PartialEq, Message)]
struct Ping {
    #[prost(string, tag = "1")]
    message: String,
}

enum Command {
    Endpoint {
        listen: SocketAddr,
        cert_path: PathBuf,
    },
    Operator {
        connect: SocketAddr,
        cert_path: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "Rustls crypto provider was already installed")?;

    match parse_command()? {
        Command::Endpoint { listen, cert_path } => run_endpoint(listen, &cert_path).await?,
        Command::Operator { connect, cert_path } => run_operator(connect, &cert_path).await?,
    }

    Ok(())
}

fn parse_command() -> Result<Command, Box<dyn Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let role = args
        .next()
        .ok_or("role is required: endpoint or operator")?;
    let address = args
        .next()
        .unwrap_or_else(|| DEFAULT_LISTEN.to_owned())
        .parse()?;
    let cert_path = PathBuf::from(args.next().unwrap_or_else(|| DEFAULT_CERT_PATH.to_owned()));

    if args.next().is_some() {
        return Err("usage: portal-desktop <endpoint|operator> [address] [certificate]".into());
    }

    match role.as_str() {
        "endpoint" => Ok(Command::Endpoint {
            listen: address,
            cert_path,
        }),
        "operator" => Ok(Command::Operator {
            connect: address,
            cert_path,
        }),
        _ => Err("role must be endpoint or operator".into()),
    }
}

async fn run_endpoint(
    listen: SocketAddr,
    cert_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let portal = Portal::new(Config::endpoint());
    let (server_config, certificate) = server_config()?;
    write_certificate(cert_path, &certificate)?;
    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    println!("portal endpoint phase: {:?}", portal.phase());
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
    let request_message = decode_grpc_message::<Ping>(&request_body)?;
    let response_message = Ping {
        message: format!("endpoint received: {}", request_message.message),
    };
    let response_body = encode_grpc_message(&response_message);

    let response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/grpc")
        .body(())?;
    stream.send_response(response).await?;
    stream.send_data(Bytes::from(response_body)).await?;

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
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let portal = Portal::new(Config::operator());
    let client_config = client_config(cert_path)?;
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse()?)?;
    endpoint.set_default_client_config(client_config);

    let connection = endpoint.connect(connect, "localhost")?.await?;
    println!("portal operator phase: {:?}", portal.phase());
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
        let request_message = Ping {
            message: "hello from operator".to_owned(),
        };
        stream
            .send_data(Bytes::from(encode_grpc_message(&request_message)))
            .await?;
        stream.finish().await?;

        let response = stream.recv_response().await?;
        if response.status() != StatusCode::OK {
            return Err(format!("unexpected HTTP/3 status: {}", response.status()).into());
        }
        let response_body = collect_client_body(&mut stream).await?;
        let response_message = decode_grpc_message::<Ping>(&response_body)?;
        let trailers = stream
            .recv_trailers()
            .await?
            .ok_or("missing gRPC trailers")?;
        if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
            return Err("gRPC status was not successful".into());
        }
        println!("operator received: {}", response_message.message);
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

fn client_config(cert_path: &Path) -> Result<quinn::ClientConfig, Box<dyn Error + Send + Sync>> {
    let certificate = CertificateDer::from(fs::read(cert_path)?);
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

fn encode_grpc_message<M: Message>(message: &M) -> Vec<u8> {
    let mut encoded = Vec::new();
    message
        .encode(&mut encoded)
        .expect("message encoding cannot fail");
    let mut frame = Vec::with_capacity(5 + encoded.len());
    frame.push(0);
    frame.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    frame.extend_from_slice(&encoded);
    frame
}

fn decode_grpc_message<M: Message + Default>(
    body: &[u8],
) -> Result<M, Box<dyn Error + Send + Sync>> {
    if body.len() < 5 || body[0] != 0 {
        return Err("invalid uncompressed gRPC frame".into());
    }
    let length = u32::from_be_bytes(body[1..5].try_into()?) as usize;
    if body.len() != length + 5 {
        return Err("gRPC frame length mismatch".into());
    }
    Ok(M::decode(&body[5..])?)
}
