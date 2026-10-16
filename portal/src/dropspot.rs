//! The caller's half of the Dropspot contract (Steps 6 and 7): one HTTP/3 request on its own
//! QUIC connection from its own socket, carrying only the pseudo-header fields HTTP/3 requires.

use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use bytes::{Buf, Bytes, BytesMut};
use http::{Method, Request, StatusCode};
use portal_core::manifest::{Host, Manifest};

use crate::transport;

/// Why a Dropspot request did not complete.
#[derive(Debug)]
pub enum RequestError {
    Connect(String),
    Http(String),
    Status(StatusCode),
    Body,
    Deadline,
}

impl fmt::Display for RequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => write!(formatter, "connect: {error}"),
            Self::Http(error) => write!(formatter, "HTTP/3: {error}"),
            Self::Status(status) => write!(formatter, "status {status}"),
            Self::Body => formatter.write_str("the body is not the contracted length"),
            Self::Deadline => formatter.write_str("the request deadline passed"),
        }
    }
}

/// The community's Dropspot list as network targets, and the request settings.
#[derive(Clone)]
struct Dropspots {
    targets: Arc<[SocketAddr]>,
    write_path: Arc<str>,
    read_path: Arc<str>,
    deadline: Duration,
    snapshot_bytes: usize,
    client: quinn::ClientConfig,
}

impl Dropspots {
    fn new(manifest: &Manifest) -> Self {
        let community = &manifest.settings().community;
        let port = community.well_known_port;
        Self {
            targets: manifest
                .settings()
                .dropspots
                .iter()
                .map(|dropspot| match dropspot.host {
                    Host::Ipv4(ip) => SocketAddr::from((ip, port)),
                    Host::Ipv6(ip) => SocketAddr::from((ip, port)),
                })
                .collect(),
            write_path: community.write_path.as_str().into(),
            read_path: community.read_path.as_str().into(),
            deadline: Duration::from_millis(community.request_deadline_ms),
            snapshot_bytes: community
                .slots_per_dropspot
                .checked_mul(community.slot_size_bytes)
                .and_then(|bytes| usize::try_from(bytes).ok())
                .unwrap_or(usize::MAX),
            client: transport::dropspot_client(Duration::from_millis(
                community.request_deadline_ms,
            )),
        }
    }

    /// One request to the Dropspot at index `y`, abandoned after `request_deadline_ms`.
    async fn request(
        &self,
        y: u16,
        method: Method,
        body: Option<Bytes>,
        limit: usize,
    ) -> Result<(StatusCode, Bytes), RequestError> {
        let target = self.targets[usize::from(y)];
        tokio::time::timeout(self.deadline, self.exchange(target, method, body, limit))
            .await
            .map_err(|_| RequestError::Deadline)?
    }

    async fn exchange(
        &self,
        target: SocketAddr,
        method: Method,
        body: Option<Bytes>,
        limit: usize,
    ) -> Result<(StatusCode, Bytes), RequestError> {
        let local = match target {
            SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
            SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
        };
        let endpoint = quinn::Endpoint::client(local)
            .map_err(|error| RequestError::Connect(error.to_string()))?;
        let result = async {
            let connection = endpoint
                .connect_with(self.client.clone(), target, &target.ip().to_string())
                .map_err(|error| RequestError::Connect(error.to_string()))?
                .await
                .map_err(|error| match error {
                    // QUIC's idle timeout is the request deadline too, and may fire first.
                    quinn::ConnectionError::TimedOut => RequestError::Deadline,
                    error => RequestError::Connect(error.to_string()),
                })?;
            let result = exchange_on(
                &connection,
                target,
                &self.path(&method),
                method,
                body,
                limit,
            )
            .await;
            connection.close(0u32.into(), b"");
            result
        }
        .await;
        endpoint.close(0u32.into(), b"");
        result
    }

    fn path(&self, method: &Method) -> Arc<str> {
        if method == Method::POST {
            self.write_path.clone()
        } else {
            self.read_path.clone()
        }
    }
}

async fn exchange_on(
    connection: &quinn::Connection,
    target: SocketAddr,
    path: &str,
    method: Method,
    body: Option<Bytes>,
    limit: usize,
) -> Result<(StatusCode, Bytes), RequestError> {
    let http = |error: &dyn fmt::Display| RequestError::Http(error.to_string());
    let (mut driver, mut sender) = h3::client::builder()
        .send_grease(false)
        .build::<_, _, Bytes>(h3_quinn::Connection::new(connection.clone()))
        .await
        .map_err(|error| http(&error))?;
    let drive = tokio::spawn(async move {
        let _ = std::future::poll_fn(|context| driver.poll_close(context)).await;
    });
    let result = async {
        let request = Request::builder()
            .method(method)
            .uri(format!("https://{target}{path}"))
            .body(())
            .map_err(|error| http(&error))?;
        let mut stream = sender
            .send_request(request)
            .await
            .map_err(|error| http(&error))?;
        // A Dropspot may answer before it has read the whole body and stop the request side,
        // so the response is read even when sending the body fails.
        let sent = match body {
            Some(body) => stream.send_data(body).await,
            None => Ok(()),
        };
        if sent.is_ok() {
            let _ = stream.finish().await;
        }
        let response = stream.recv_response().await.map_err(|error| http(&error))?;
        let mut received = BytesMut::new();
        while let Some(mut chunk) = stream.recv_data().await.map_err(|error| http(&error))? {
            if received.len() + chunk.remaining() > limit {
                return Err(RequestError::Body);
            }
            while chunk.has_remaining() {
                let piece = chunk.chunk();
                received.extend_from_slice(piece);
                let length = piece.len();
                chunk.advance(length);
            }
        }
        Ok((response.status(), received.freeze()))
    }
    .await;
    drive.abort();
    result
}

/// The pitcher's side: it writes, and has no way to read.
#[derive(Clone)]
pub struct DropspotWriter(Dropspots);

impl DropspotWriter {
    pub fn new(manifest: &Manifest) -> Self {
        Self(Dropspots::new(manifest))
    }

    /// `write(y, body)`: POSTs `body` to Dropspot index `y`, returning the status.
    pub async fn write(&self, y: u16, body: Bytes) -> Result<StatusCode, RequestError> {
        let (status, _) = self.0.request(y, Method::POST, Some(body), 0).await?;
        Ok(status)
    }
}

/// The catcher's side: it reads, and has no way to write.
#[derive(Clone)]
pub struct DropspotReader(Dropspots);

impl DropspotReader {
    pub fn new(manifest: &Manifest) -> Self {
        Self(Dropspots::new(manifest))
    }

    /// `read(y)`: every slot of Dropspot index `y`, checked to be 200 and exactly
    /// `slots_per_dropspot x slot_size_bytes` bytes.
    pub async fn read(&self, y: u16) -> Result<Bytes, RequestError> {
        let expected = self.0.snapshot_bytes;
        let (status, body) = self.0.request(y, Method::GET, None, expected).await?;
        if status != StatusCode::OK {
            return Err(RequestError::Status(status));
        }
        if body.len() != expected {
            return Err(RequestError::Body);
        }
        Ok(body)
    }
}
