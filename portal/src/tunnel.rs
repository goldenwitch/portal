//! Step 11's ready tunnel: the HTTP/3 connection authenticated by both pinned keys, which the
//! application uses directly.

use std::net::SocketAddr;

use bytes::Bytes;
use http::Request;
use tokio::task::JoinHandle;

use crate::Error;

/// `H3_NO_ERROR`, the code of a graceful close.
pub(crate) const H3_NO_ERROR: u32 = 0x100;

/// An HTTP/3 request stream the pitcher answers.
pub type ServerStream = h3::server::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>;
/// The HTTP/3 client half of a tunnel, as the catcher holds it.
pub type SendRequest = h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>;

/// An HTTP/3 client over `connection`, its driver spawned.
pub(crate) async fn h3_client(
    connection: &quinn::Connection,
) -> Result<(SendRequest, JoinHandle<()>), h3::error::ConnectionError> {
    let (mut driver, sender) = h3::client::builder()
        .send_grease(false)
        .build(h3_quinn::Connection::new(connection.clone()))
        .await?;
    let driver = tokio::spawn(async move {
        let _ = std::future::poll_fn(|context| driver.poll_close(context)).await;
    });
    Ok((sender, driver))
}

/// The pitcher's ready tunnel: an HTTP/3 server connection of one window.
pub struct PitcherTunnel {
    pub(crate) window: u64,
    pub(crate) connection: quinn::Connection,
    pub(crate) h3: h3::server::Connection<h3_quinn::Connection, Bytes>,
}

impl PitcherTunnel {
    /// The window whose knock admitted this tunnel.
    pub fn window(&self) -> u64 {
        self.window
    }

    /// The catcher's address, the source the knock admitted.
    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    pub fn quic(&self) -> &quinn::Connection {
        &self.connection
    }

    /// The next request over the tunnel, or `None` once the catcher is done with it.
    pub async fn next_request(&mut self) -> Result<Option<(Request<()>, ServerStream)>, Error> {
        match self.h3.accept().await {
            Ok(Some(resolver)) => resolver
                .resolve_request()
                .await
                .map(Some)
                .map_err(Error::tunnel),
            Ok(None) => Ok(None),
            Err(error) if error.is_h3_no_error() => Ok(None),
            Err(error) => Err(Error::tunnel(error)),
        }
    }

    pub fn close(&self) {
        self.connection.close(H3_NO_ERROR.into(), b"");
    }
}

/// The catcher's ready tunnel: an HTTP/3 client connection to the pitcher of one window.
pub struct CatcherTunnel {
    pub(crate) window: u64,
    pub(crate) connection: quinn::Connection,
    pub(crate) sender: SendRequest,
    pub(crate) driver: JoinHandle<()>,
    pub(crate) endpoint: quinn::Endpoint,
}

impl CatcherTunnel {
    /// The window this tunnel's knock was keyed by.
    pub fn window(&self) -> u64 {
        self.window
    }

    /// The pitcher's address that answered the knock.
    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    pub fn quic(&self) -> &quinn::Connection {
        &self.connection
    }

    /// A handle that sends HTTP/3 requests over the tunnel.
    pub fn sender(&self) -> SendRequest {
        self.sender.clone()
    }

    pub fn close(&self) {
        self.connection.close(H3_NO_ERROR.into(), b"");
    }

    /// Closes the tunnel and waits until the pitcher has been told.
    pub async fn finish(self) {
        self.close();
        self.endpoint.wait_idle().await;
    }
}

impl Drop for CatcherTunnel {
    fn drop(&mut self) {
        self.driver.abort();
    }
}
