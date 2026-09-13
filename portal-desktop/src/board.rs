use std::{
    collections::BTreeMap,
    error::Error,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use bytes::Bytes;
use h3::error::{ConnectionError, StreamError};
use h3_quinn::quinn;
use http::{header::CONTENT_TYPE, Method, Request, Response, StatusCode};
use portal::{
    AsyncBoardTransport, BoardEndpoint, BoardEndpointService, BoardOrder, BoardPacket,
    BoardPostFuture, BoardProfile, BoardReadFuture, ChannelChunk, ChunkReconstructor,
    ContinuousDecryption, PacketCodec, PortalChannel, ProtocolPayload, Reconstructor,
    RendezvousContext, BOARD_ENDPOINT_COUNT,
};
use portal_compose::BoardManifest;
use tokio::sync::Mutex;

type BoardError = Box<dyn Error + Send + Sync>;

const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

#[derive(Clone)]
pub struct BoardConfig {
    servers: Vec<BoardServerTarget>,
    certificate_path: Option<PathBuf>,
}

#[derive(Clone)]
struct BoardServerTarget {
    address: String,
    server_name: String,
}

impl BoardConfig {
    pub fn new(address: SocketAddr, certificate_path: impl AsRef<Path>) -> Self {
        Self {
            servers: (0..BOARD_ENDPOINT_COUNT)
                .map(|_| BoardServerTarget {
                    address: address.to_string(),
                    server_name: "localhost".to_owned(),
                })
                .collect(),
            certificate_path: Some(certificate_path.as_ref().to_owned()),
        }
    }

    pub fn from_manifest(manifest: &BoardManifest) -> Result<Self, BoardError> {
        if manifest.servers.len() != BOARD_ENDPOINT_COUNT {
            return Err("board manifest does not contain 16 servers".into());
        }
        let servers = manifest
            .servers
            .iter()
            .map(|server| BoardServerTarget {
                address: server.address.clone(),
                server_name: server.server_name.clone(),
            })
            .collect();
        Ok(Self {
            servers,
            certificate_path: None,
        })
    }

    pub fn with_manifest(self, manifest: &BoardManifest) -> Result<Self, BoardError> {
        if manifest.servers.len() != BOARD_ENDPOINT_COUNT {
            return Err("board manifest does not contain 16 servers".into());
        }
        let servers = manifest
            .servers
            .iter()
            .map(|server| {
                Ok(BoardServerTarget {
                    address: server.address.clone(),
                    server_name: server.server_name.clone(),
                })
            })
            .collect::<Result<Vec<_>, Box<dyn Error + Send + Sync>>>()?;
        Ok(Self { servers, ..self })
    }
}

pub struct BoardRendezvousProvider {
    transport: HttpBoardTransport,
    profile: BoardProfile,
    channel: PortalChannel,
}

impl BoardRendezvousProvider {
    pub fn from_config(config: &BoardConfig, channel: PortalChannel) -> Result<Self, BoardError> {
        let certificate_der = config
            .certificate_path
            .as_ref()
            .map(std::fs::read)
            .transpose()?;
        Ok(Self {
            transport: HttpBoardTransport::new(config.servers.clone(), certificate_der),
            profile: BoardProfile::standard(),
            channel,
        })
    }

    pub async fn publish_forever(
        &mut self,
        rendezvous: &RendezvousContext,
    ) -> Result<(), BoardError> {
        let chunks = split_chunks(&rendezvous.encode_board_payload());
        let order = self.profile.order();
        let mut round = 0u64;
        loop {
            let channel = self.channel.clone();
            let codec = channel.codec(round);
            for (position, &endpoint) in order.endpoints().iter().enumerate() {
                let packet = codec
                    .encode(endpoint, &chunks[position])
                    .map_err(|error| format!("board publish encode failed: {error}"))?;
                self.transport
                    .post(endpoint, packet)
                    .await
                    .map_err(|error| format!("board publish failed: {error:?}"))?;
            }
            println!("endpoint board round {round} posted");
            round = round.saturating_add(1);
            tokio::time::sleep(std::time::Duration::from_millis(5000)).await;
        }
    }

    pub async fn resolve(&mut self) -> Result<RendezvousContext, BoardError> {
        let mut decryption = ContinuousDecryption::new(self.channel.required_rounds())
            .map_err(|error| format!("invalid board channel: {error}"))?;
        let order = self.profile.order();
        for _attempt in 0..160 {
            if let Some((round, payload)) = self.read_round(&order).await? {
                match RendezvousContext::decode_board_payload(payload.as_bytes()) {
                    Ok(rendezvous) => {
                        if decryption.accept_round(round, true) {
                            return Ok(rendezvous);
                        }
                    }
                    Err(_) => {
                        decryption.accept(false);
                    }
                }
            } else {
                decryption.accept(false);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        Err("board did not reconstruct a continuous announcement before timeout".into())
    }

    async fn read_round(
        &mut self,
        order: &BoardOrder,
    ) -> Result<Option<(u64, ProtocolPayload)>, BoardError> {
        let channel = self.channel.clone();
        let codec = channel.codec(0);
        let mut reconstructors = BTreeMap::new();

        for &endpoint in order.endpoints() {
            let packet = self
                .transport
                .read(endpoint)
                .await
                .map_err(|error| format!("board read failed: {error:?}"))?;
            let Some(packet) = packet else {
                continue;
            };
            let Some((packet_round, decoded)) = codec
                .decode_with_round(endpoint, &packet)
                .map_err(|error| format!("board decode failed: {error}"))?
            else {
                continue;
            };
            reconstructors
                .entry(packet_round)
                .or_insert_with(ChunkReconstructor::new)
                .accept(endpoint, decoded)?;
        }

        for (round, reconstructor) in reconstructors.into_iter().rev() {
            if let Some(payload) = reconstructor.finish()? {
                return Ok(Some((round, payload)));
            }
        }
        Ok(None)
    }
}

fn split_chunks(payload: &[u8]) -> Vec<ProtocolPayload> {
    let total = BOARD_ENDPOINT_COUNT;
    let chunk_size = payload.len().div_ceil(total).max(1);
    (0..total)
        .map(|index| {
            let start = index * chunk_size;
            let end = (start + chunk_size).min(payload.len());
            ChannelChunk::new(
                index as u32,
                total as u32,
                ProtocolPayload::new(payload.get(start..end).unwrap_or_default().to_vec()),
            )
            .expect("the standard board chunk profile is valid")
            .encode_payload()
        })
        .collect()
}

fn server_port(address: &str) -> Result<u16, BoardError> {
    address
        .rsplit_once(':')
        .ok_or("board server address needs a port")?
        .1
        .parse()
        .map_err(|error| format!("invalid board server port: {error}").into())
}

struct HttpBoardTransport {
    servers: Vec<BoardServerTarget>,
    certificate_der: Option<Vec<u8>>,
}

impl HttpBoardTransport {
    fn new(servers: Vec<BoardServerTarget>, certificate_der: Option<Vec<u8>>) -> Self {
        Self {
            servers,
            certificate_der,
        }
    }

    async fn request(
        &self,
        endpoint: BoardEndpoint,
        body: Option<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>, BoardError> {
        let server = self
            .servers
            .get(endpoint.index())
            .ok_or("board endpoint has no known server")?;
        let (client_config, server_name) = match &self.certificate_der {
            Some(certificate_der) => {
                let rendezvous = RendezvousContext::new(
                    server.address.clone(),
                    server.server_name.clone(),
                    certificate_der.clone(),
                )?;
                (
                    super::client_config(&rendezvous)?,
                    rendezvous.server_name().to_owned(),
                )
            }
            None => (
                super::public_client_config(&server.server_name)?,
                server.server_name.clone(),
            ),
        };
        let mut addresses = tokio::net::lookup_host(&server.address).await?;
        let address = addresses
            .next()
            .ok_or("board server address did not resolve")?;
        let mut endpoint_handle = quinn::Endpoint::client("127.0.0.1:0".parse()?)?;
        endpoint_handle.set_default_client_config(client_config);

        let connection = endpoint_handle
            .connect(address, &server_name)?
            .await
            .map_err(|error| format!("board QUIC connect failed: {error:?}"))?;
        let h3_connection = h3_quinn::Connection::new(connection.clone());
        let (mut driver, mut send_request) = h3::client::new(h3_connection)
            .await
            .map_err(|error| format!("board HTTP/3 setup failed: {error:?}"))?;
        let operation = if body.is_some() { "post" } else { "read" };
        let path = format!(
            "https://{}:{}/board/v1/endpoint/{}/{}",
            server.server_name,
            server_port(&server.address)?,
            endpoint.index(),
            operation,
        );

        let drive = async move {
            Err::<(), ConnectionError>(
                std::future::poll_fn(|context| driver.poll_close(context)).await,
            )
        };
        let request = async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(())?;
            let mut stream = send_request
                .send_request(request)
                .await
                .map_err(|error| format!("board request open failed: {error:?}"))?;
            if let Some(body) = body {
                stream
                    .send_data(Bytes::from(body))
                    .await
                    .map_err(|error| format!("board request body failed: {error:?}"))?;
                stream
                    .finish()
                    .await
                    .map_err(|error| format!("board request finish failed: {error:?}"))?;
            }
            let response = stream
                .recv_response()
                .await
                .map_err(|error| format!("board response headers failed: {error:?}"))?;
            let response_body = match response.status() {
                StatusCode::OK => Some(
                    super::collect_client_body(&mut stream)
                        .await
                        .map_err(|error| format!("board response body failed: {error:?}"))?,
                ),
                StatusCode::NO_CONTENT => None,
                status => return Err(format!("board endpoint returned {status}").into()),
            };
            Ok::<_, BoardError>(response_body)
        };

        let drive_handle = tokio::spawn(drive);
        let response_body = match request.await {
            Ok(response_body) => response_body,
            Err(error) => {
                connection.close(quinn::VarInt::from_u32(0), b"board request failed");
                drive_handle.abort();
                return Err(error);
            }
        };
        connection.close(quinn::VarInt::from_u32(0), b"board request complete");
        drive_handle.abort();
        endpoint_handle.wait_idle().await;
        Ok(response_body)
    }
}

impl AsyncBoardTransport for HttpBoardTransport {
    type Error = BoardError;

    fn post<'a>(
        &'a mut self,
        endpoint: BoardEndpoint,
        packet: BoardPacket,
    ) -> BoardPostFuture<'a, Self::Error> {
        Box::pin(async move {
            self.request(endpoint, Some(packet.as_bytes().to_vec()))
                .await
                .map(|_| ())
        })
    }

    fn read<'a>(&'a mut self, endpoint: BoardEndpoint) -> BoardReadFuture<'a, Self::Error> {
        Box::pin(async move {
            self.request(endpoint, None)
                .await
                .map(|body| body.map(BoardPacket::new))
        })
    }
}

struct BoardState {
    services: [BoardEndpointService; BOARD_ENDPOINT_COUNT],
}

impl BoardState {
    fn new() -> Self {
        let profile = BoardProfile::standard();
        Self {
            services: std::array::from_fn(|index| {
                BoardEndpointService::new(profile.endpoints()[index])
            }),
        }
    }
}

pub async fn run_board(listen: SocketAddr, certificate_path: &Path) -> Result<(), BoardError> {
    let (server_config, certificate) = super::server_config()?;
    super::write_certificate(certificate_path, &certificate)?;
    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    let state = Arc::new(Mutex::new(BoardState::new()));
    println!("board service listening on {listen}");
    println!("board certificate: {}", certificate_path.display());

    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = serve_board_connection(incoming, state).await {
                eprintln!("board connection failed: {error}");
            }
        });
    }

    endpoint.wait_idle().await;
    Ok(())
}

async fn serve_board_connection(
    incoming: quinn::Incoming,
    state: Arc<Mutex<BoardState>>,
) -> Result<(), BoardError> {
    let connection = incoming.await?;
    let mut h3_connection =
        h3::server::Connection::new(h3_quinn::Connection::new(connection)).await?;
    loop {
        match h3_connection.accept().await {
            Ok(Some(resolver)) => handle_board_request(resolver, state.clone()).await?,
            Ok(None) => break,
            Err(error) if error.is_h3_no_error() => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn handle_board_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    state: Arc<Mutex<BoardState>>,
) -> Result<(), BoardError>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    let suffix = request
        .uri()
        .path()
        .strip_prefix(BOARD_PATH_PREFIX)
        .ok_or("invalid board endpoint path")?;
    let (index_text, operation) = suffix
        .split_once('/')
        .ok_or("invalid board endpoint operation")?;
    let index = index_text.parse::<usize>()?;
    if index >= BOARD_ENDPOINT_COUNT {
        send_board_response(&mut stream, StatusCode::BAD_REQUEST, None).await?;
        return Ok(());
    }

    match operation {
        "post" => {
            let body = super::collect_server_body(&mut stream).await?;
            state.lock().await.services[index].post(BoardPacket::new(body));
            send_board_response(&mut stream, StatusCode::NO_CONTENT, None).await?;
        }
        "read" => {
            let packet = state.lock().await.services[index].read();
            send_board_response(
                &mut stream,
                if packet.is_some() {
                    StatusCode::OK
                } else {
                    StatusCode::NO_CONTENT
                },
                packet.map(|packet| packet.as_bytes().to_vec()),
            )
            .await?;
        }
        _ => send_board_response(&mut stream, StatusCode::METHOD_NOT_ALLOWED, None).await?,
    }

    Ok(())
}

async fn send_board_response<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    status: StatusCode,
    body: Option<Vec<u8>>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    let mut response = Response::new(());
    *response.status_mut() = status;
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
