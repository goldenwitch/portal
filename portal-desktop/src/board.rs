use std::{
    convert::Infallible,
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
    post_all_async, read_all_async, AsyncBoardTransport, BoardChannelId, BoardEndpoint,
    BoardEndpointService, BoardPacket, BoardPostFuture, BoardProfile, BoardReadFuture, PacketCodec,
    ProtocolPayload, Reconstructor, RendezvousContext, BOARD_ENDPOINT_COUNT,
};
use tokio::sync::Mutex;

type BoardError = Box<dyn Error + Send + Sync>;

const BOARD_PATH_PREFIX: &str = "/board/v1/channel/";

#[derive(Clone)]
pub struct BoardConfig {
    address: SocketAddr,
    certificate_path: PathBuf,
}

impl BoardConfig {
    pub fn new(address: SocketAddr, certificate_path: impl AsRef<Path>) -> Self {
        Self {
            address,
            certificate_path: certificate_path.as_ref().to_owned(),
        }
    }
}

pub struct BoardRendezvousProvider {
    transport: HttpBoardTransport,
    profile: BoardProfile,
    channel: BoardChannelId,
}

impl BoardRendezvousProvider {
    pub fn from_config(config: &BoardConfig) -> Result<Self, BoardError> {
        let certificate_der = std::fs::read(&config.certificate_path)?;
        Ok(Self {
            transport: HttpBoardTransport::new(config.address, certificate_der),
            profile: BoardProfile::standard(),
            channel: BoardChannelId::new(1),
        })
    }

    pub async fn publish(&mut self, rendezvous: &RendezvousContext) -> Result<(), BoardError> {
        let payload = ProtocolPayload::new(rendezvous.encode_board_payload());
        let codec = RawBoardCodec::new(self.channel);
        post_all_async(&mut self.transport, &codec, &self.profile, &payload)
            .await
            .map_err(|error| format!("board publish failed: {error:?}"))?;
        Ok(())
    }

    pub async fn resolve(&mut self) -> Result<RendezvousContext, BoardError> {
        let codec = RawBoardCodec::new(self.channel);
        for _attempt in 0..80 {
            let report = read_all_async(
                &mut self.transport,
                &codec,
                &self.profile,
                BoardReconstructor::default(),
            )
            .await
            .map_err(|error| format!("board read failed: {error:?}"))?;
            if let Some(payload) = report.reconstructed().as_ref() {
                return RendezvousContext::decode_board_payload(payload.as_bytes())
                    .map_err(|error| format!("board announcement was invalid: {error:?}").into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        Err("board did not reconstruct a consistent announcement before timeout".into())
    }
}

struct RawBoardCodec {
    channel: BoardChannelId,
}

impl RawBoardCodec {
    fn new(channel: BoardChannelId) -> Self {
        Self { channel }
    }
}

impl PacketCodec for RawBoardCodec {
    type Error = Infallible;

    fn channel(&self) -> BoardChannelId {
        self.channel
    }

    fn encode(
        &self,
        _endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error> {
        Ok(BoardPacket::new(self.channel, payload.as_bytes().to_vec()))
    }

    fn decode(
        &self,
        _endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error> {
        Ok(Some(ProtocolPayload::new(packet.as_bytes().to_vec())))
    }
}

struct BoardReconstructor {
    payload: Option<ProtocolPayload>,
    consistent: bool,
}

impl Default for BoardReconstructor {
    fn default() -> Self {
        Self {
            payload: None,
            consistent: true,
        }
    }
}

impl Reconstructor for BoardReconstructor {
    type Output = Option<ProtocolPayload>;
    type Error = Infallible;

    fn accept(
        &mut self,
        _endpoint: BoardEndpoint,
        payload: ProtocolPayload,
    ) -> Result<(), Self::Error> {
        match &self.payload {
            Some(existing) if existing != &payload => self.consistent = false,
            None => self.payload = Some(payload),
            Some(_) => {}
        }
        Ok(())
    }

    fn finish(self) -> Result<Self::Output, Self::Error> {
        if self.consistent {
            Ok(self.payload)
        } else {
            Ok(None)
        }
    }
}

struct HttpBoardTransport {
    address: SocketAddr,
    certificate_der: Vec<u8>,
}

impl HttpBoardTransport {
    fn new(address: SocketAddr, certificate_der: Vec<u8>) -> Self {
        Self {
            address,
            certificate_der,
        }
    }

    async fn request(
        &self,
        channel: BoardChannelId,
        endpoint: BoardEndpoint,
        body: Option<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>, BoardError> {
        let rendezvous = RendezvousContext::new(
            self.address.to_string(),
            "localhost",
            self.certificate_der.clone(),
        )?;
        let client_config = super::client_config(&rendezvous)?;
        let mut endpoint_handle = quinn::Endpoint::client("127.0.0.1:0".parse()?)?;
        endpoint_handle.set_default_client_config(client_config);

        let connection = endpoint_handle
            .connect(self.address, rendezvous.server_name())?
            .await
            .map_err(|error| format!("board QUIC connect failed: {error:?}"))?;
        let h3_connection = h3_quinn::Connection::new(connection.clone());
        let (mut driver, mut send_request) = h3::client::new(h3_connection)
            .await
            .map_err(|error| format!("board HTTP/3 setup failed: {error:?}"))?;
        let operation = if body.is_some() { "post" } else { "read" };
        let path = format!(
            "https://localhost:{}/board/v1/channel/{}/endpoint/{}/{}",
            self.address.port(),
            channel.value(),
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
            self.request(packet.channel(), endpoint, Some(packet.as_bytes().to_vec()))
                .await
                .map(|_| ())
        })
    }

    fn read<'a>(
        &'a mut self,
        endpoint: BoardEndpoint,
        channel: BoardChannelId,
    ) -> BoardReadFuture<'a, Self::Error> {
        Box::pin(async move {
            self.request(channel, endpoint, None)
                .await
                .map(|body| body.map(|body| BoardPacket::new(channel, body)))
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
    let (channel_text, suffix) = suffix
        .split_once("/endpoint/")
        .ok_or("invalid board channel path")?;
    let channel = channel_text.parse::<u64>()?;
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
            state.lock().await.services[index]
                .post(BoardPacket::new(BoardChannelId::new(channel), body));
            send_board_response(&mut stream, StatusCode::NO_CONTENT, None).await?;
        }
        "read" => {
            let packet = state.lock().await.services[index].read(BoardChannelId::new(channel));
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
