//! A Dropspot: the store of Steps 6 and 7, served over HTTP/3 on QUIC.
//!
//! It holds `slots_per_dropspot` slots of `slot_size_bytes` bytes, replaces a slot chosen
//! uniformly at random on each write, and returns every slot on each read. It authenticates,
//! decrypts, validates, and logs nothing.

use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use bytes::{Buf, Bytes};
use http::{Method, Response, StatusCode};
use portal::{
    OsEntropy,
    core::entropy,
    manifest::{Host, Manifest},
    transport,
};
use tokio::task::JoinHandle;

/// The settings a Dropspot's operator sets; every Dropspot of a community uses the community's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub slots_per_dropspot: usize,
    pub slot_size_bytes: usize,
    pub write_path: String,
    pub read_path: String,
}

impl Settings {
    /// The community's values of the settings a Dropspot uses.
    pub fn of(manifest: &Manifest) -> Self {
        let community = &manifest.settings().community;
        Self {
            slots_per_dropspot: community.slots_per_dropspot as usize,
            slot_size_bytes: community.slot_size_bytes as usize,
            write_path: community.write_path.clone(),
            read_path: community.read_path.clone(),
        }
    }
}

impl Default for Settings {
    /// The reference values of `spec/settings.md`.
    fn default() -> Self {
        Self {
            slots_per_dropspot: 16,
            slot_size_bytes: 65_536,
            write_path: "/dropspot/write".to_owned(),
            read_path: "/dropspot/read".to_owned(),
        }
    }
}

/// The address Dropspot index `index` of `manifest` is served at: its host and the community's
/// `well_known_port`.
pub fn target(manifest: &Manifest, index: usize) -> Option<SocketAddr> {
    let port = manifest.settings().community.well_known_port;
    manifest
        .settings()
        .dropspots
        .get(index)
        .map(|dropspot| match dropspot.host {
            Host::Ipv4(ip) => SocketAddr::from((ip, port)),
            Host::Ipv6(ip) => SocketAddr::from((ip, port)),
        })
}

/// The slots, each starting as bytes drawn from secure entropy.
pub struct Slots {
    slot_size_bytes: usize,
    slots_per_dropspot: u64,
    bytes: Mutex<Vec<u8>>,
}

impl Slots {
    pub fn new(settings: &Settings) -> io::Result<Self> {
        let mut bytes = vec![0; settings.slots_per_dropspot * settings.slot_size_bytes];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            slot_size_bytes: settings.slot_size_bytes,
            slots_per_dropspot: settings.slots_per_dropspot as u64,
            bytes: Mutex::new(bytes),
        })
    }

    /// `store(body)`: replaces a slot chosen uniformly from secure entropy, without saying which.
    pub fn store(&self, body: &[u8]) -> StatusCode {
        if body.len() > self.slot_size_bytes {
            return StatusCode::PAYLOAD_TOO_LARGE;
        }
        if body.len() < self.slot_size_bytes {
            return StatusCode::BAD_REQUEST;
        }
        let Ok(slot) = entropy::below(&mut OsEntropy, self.slots_per_dropspot) else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        let start = slot as usize * self.slot_size_bytes;
        let mut bytes = self.bytes.lock().expect("slot lock");
        bytes[start..start + self.slot_size_bytes].copy_from_slice(body);
        StatusCode::NO_CONTENT
    }

    /// `snapshot()`: every slot, in slot order.
    pub fn snapshot(&self) -> Bytes {
        Bytes::copy_from_slice(&self.bytes.lock().expect("slot lock"))
    }
}

/// A Dropspot serving its slots at one address.
pub struct Dropspot {
    endpoint: quinn::Endpoint,
    slots: Arc<Slots>,
    task: JoinHandle<()>,
}

impl Dropspot {
    /// Serves fresh slots at `bind` over HTTP/3, with a self-signed certificate of its own.
    pub fn serve(bind: SocketAddr, settings: Settings) -> io::Result<Self> {
        let config = transport::dropspot_server().map_err(io::Error::other)?;
        let endpoint = quinn::Endpoint::server(config, bind)?;
        let slots = Arc::new(Slots::new(&settings)?);
        let task = tokio::spawn(accept(endpoint.clone(), slots.clone(), Arc::new(settings)));
        Ok(Self {
            endpoint,
            slots,
            task,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    pub fn slots(&self) -> &Slots {
        &self.slots
    }
}

impl Drop for Dropspot {
    fn drop(&mut self) {
        self.task.abort();
        self.endpoint.close(0u32.into(), b"");
    }
}

async fn accept(endpoint: quinn::Endpoint, slots: Arc<Slots>, settings: Arc<Settings>) {
    while let Some(incoming) = endpoint.accept().await {
        let (slots, settings) = (slots.clone(), settings.clone());
        tokio::spawn(async move {
            let Ok(connection) = incoming.await else {
                return;
            };
            let Ok(mut h3) = h3::server::builder()
                .send_grease(false)
                .build::<_, Bytes>(h3_quinn::Connection::new(connection))
                .await
            else {
                return;
            };
            while let Ok(Some(resolver)) = h3.accept().await {
                let (slots, settings) = (slots.clone(), settings.clone());
                tokio::spawn(async move {
                    if let Ok((request, stream)) = resolver.resolve_request().await {
                        let _ = respond(request, stream, &slots, &settings).await;
                    }
                });
            }
        });
    }
}

async fn respond(
    request: http::Request<()>,
    mut stream: h3::server::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>,
    slots: &Slots,
    settings: &Settings,
) -> Result<(), h3::error::StreamError> {
    let path = request.uri().path();
    let (status, body) = if request.method() == Method::POST && path == settings.write_path {
        (
            store(&mut stream, slots, settings.slot_size_bytes).await?,
            None,
        )
    } else if request.method() == Method::GET && path == settings.read_path {
        (StatusCode::OK, Some(slots.snapshot()))
    } else {
        (StatusCode::METHOD_NOT_ALLOWED, None)
    };
    let response = Response::builder()
        .status(status)
        .body(())
        .expect("a status alone makes a response");
    stream.send_response(response).await?;
    if let Some(body) = body {
        stream.send_data(body).await?;
    }
    stream.finish().await
}

/// Reads a write's body, stopping one byte past a slot, and stores it.
async fn store(
    stream: &mut h3::server::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>,
    slots: &Slots,
    slot_size_bytes: usize,
) -> Result<StatusCode, h3::error::StreamError> {
    let mut body = Vec::with_capacity(slot_size_bytes);
    while let Some(mut chunk) = stream.recv_data().await? {
        while chunk.has_remaining() {
            let piece = chunk.chunk();
            body.extend_from_slice(piece);
            let length = piece.len();
            chunk.advance(length);
        }
        if body.len() > slot_size_bytes {
            // Answer early; dropping the stream afterward stops the request side
            // (RFC 9114, 4.1). h3-quinn 0.0.10 panics on an explicit stop_sending while a read
            // is in flight.
            return Ok(StatusCode::PAYLOAD_TOO_LARGE);
        }
    }
    Ok(slots.store(&body))
}
