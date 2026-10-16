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

use bytes::{BufMut, Bytes};
use http::{Method, Response, StatusCode};
use portal::{OsEntropy, core::entropy, manifest::Community, transport};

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
    pub fn of(community: &Community) -> Self {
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

/// The slots, each starting as bytes drawn from secure entropy, and the settings they are served
/// under.
struct Slots {
    settings: Settings,
    bytes: Mutex<Vec<u8>>,
}

impl Slots {
    fn new(settings: Settings) -> io::Result<Self> {
        let mut bytes = vec![0; settings.slots_per_dropspot * settings.slot_size_bytes];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            settings,
            bytes: Mutex::new(bytes),
        })
    }

    /// `store(body)`: replaces a slot chosen uniformly from secure entropy, without saying which.
    /// The body reader has already answered a body longer than a slot.
    fn store(&self, body: &[u8]) -> StatusCode {
        let size = self.settings.slot_size_bytes;
        if body.len() != size {
            return StatusCode::BAD_REQUEST;
        }
        let slots = self.settings.slots_per_dropspot as u64;
        let Ok(slot) = entropy::below(&mut OsEntropy, slots) else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        let start = slot as usize * size;
        let mut bytes = self.bytes.lock().expect("slot lock");
        bytes[start..start + size].copy_from_slice(body);
        StatusCode::NO_CONTENT
    }

    /// `snapshot()`: every slot, in slot order.
    fn snapshot(&self) -> Bytes {
        Bytes::copy_from_slice(&self.bytes.lock().expect("slot lock"))
    }
}

/// A Dropspot serving its slots at one address.
pub struct Dropspot {
    endpoint: quinn::Endpoint,
    slots: Arc<Slots>,
}

impl Dropspot {
    /// Serves fresh slots at `bind` over HTTP/3, with a self-signed certificate of its own.
    pub fn serve(bind: SocketAddr, settings: Settings) -> io::Result<Self> {
        let config = transport::dropspot_server().map_err(io::Error::other)?;
        let endpoint = quinn::Endpoint::server(config, bind)?;
        let slots = Arc::new(Slots::new(settings)?);
        tokio::spawn(accept(endpoint.clone(), slots.clone()));
        Ok(Self { endpoint, slots })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    /// Every slot, in slot order.
    pub fn snapshot(&self) -> Bytes {
        self.slots.snapshot()
    }
}

impl Drop for Dropspot {
    /// Closing the endpoint also ends the accept loop.
    fn drop(&mut self) {
        self.endpoint.close(0u32.into(), b"");
    }
}

async fn accept(endpoint: quinn::Endpoint, slots: Arc<Slots>) {
    while let Some(incoming) = endpoint.accept().await {
        let slots = slots.clone();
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
                let slots = slots.clone();
                tokio::spawn(async move {
                    if let Ok((request, stream)) = resolver.resolve_request().await {
                        let _ = respond(request, stream, &slots).await;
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
) -> Result<(), h3::error::StreamError> {
    let (path, settings) = (request.uri().path(), &slots.settings);
    let (status, body) = if request.method() == Method::POST && path == settings.write_path {
        (store(&mut stream, slots).await?, None)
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
) -> Result<StatusCode, h3::error::StreamError> {
    let size = slots.settings.slot_size_bytes;
    let mut body = Vec::with_capacity(size);
    while let Some(chunk) = stream.recv_data().await? {
        body.put(chunk);
        if body.len() > size {
            // Answer early; dropping the stream afterward stops the request side
            // (RFC 9114, 4.1). h3-quinn 0.0.10 panics on an explicit stop_sending while a read
            // is in flight.
            return Ok(StatusCode::PAYLOAD_TOO_LARGE);
        }
    }
    Ok(slots.store(&body))
}
