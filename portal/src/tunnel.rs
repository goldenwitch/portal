//! Step 11's ready tunnel.

use std::{
    future::poll_fn,
    task::{Context, Poll},
};

use bytes::Bytes;
use h3::{
    error::{Code, ConnectionError},
    quic::{self, ConnectionErrorIncoming, StreamErrorIncoming},
};
use http::Request;
use portal_core::knock::Pins;
use tokio::{sync::oneshot, task::JoinHandle};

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
) -> Result<(SendRequest, JoinHandle<()>), ConnectionError> {
    let (mut driver, sender) = h3::client::builder()
        .send_grease(false)
        .build(h3_quinn::Connection::new(connection.clone()))
        .await?;
    let driver = tokio::spawn(async move {
        let _ = poll_fn(|context| driver.poll_close(context)).await;
    });
    Ok((sender, driver))
}

/// The catcher's HTTP/3 client over a tunnel's `connection`, its driver spawned once the
/// pitcher's first stream arrives, or the error that closed the connection first. TLS 1.3
/// completes the catcher's side of a handshake before the pitcher's, and the pitcher opens HTTP/3
/// streams only once its own side has completed, so that stream shows it did.
pub(crate) async fn tunnel_client(
    connection: &quinn::Connection,
) -> Result<(SendRequest, JoinHandle<()>), ConnectionError> {
    let (opened, mut pitched) = oneshot::channel();
    let (mut driver, sender) = h3::client::builder()
        .send_grease(false)
        .build(Watched {
            quic: h3_quinn::Connection::new(connection.clone()),
            opened: Some(opened),
        })
        .await?;
    // Driven here until then, so a dial abandoned meanwhile leaves no driver behind.
    tokio::select! {
        biased;
        Ok(()) = &mut pitched => {}
        error = poll_fn(|context| driver.poll_close(context)) => return Err(error),
    }
    let driver = tokio::spawn(async move {
        let _ = poll_fn(|context| driver.poll_close(context)).await;
    });
    Ok((sender, driver))
}

/// A tunnel's QUIC connection as the catcher's HTTP/3 client sees it, which tells `opened` when
/// the pitcher's first unidirectional stream arrives.
struct Watched {
    quic: h3_quinn::Connection,
    opened: Option<oneshot::Sender<()>>,
}

impl quic::OpenStreams<Bytes> for Watched {
    type BidiStream = h3_quinn::BidiStream<Bytes>;
    type SendStream = h3_quinn::SendStream<Bytes>;

    fn poll_open_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
        quic::OpenStreams::<Bytes>::poll_open_bidi(&mut self.quic, context)
    }

    fn poll_open_send(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
        quic::OpenStreams::<Bytes>::poll_open_send(&mut self.quic, context)
    }

    fn close(&mut self, code: Code, reason: &[u8]) {
        quic::OpenStreams::<Bytes>::close(&mut self.quic, code, reason);
    }
}

impl quic::Connection<Bytes> for Watched {
    type RecvStream = h3_quinn::RecvStream;
    type OpenStreams = h3_quinn::OpenStreams;

    fn poll_accept_recv(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::RecvStream, ConnectionErrorIncoming>> {
        let accepted = quic::Connection::<Bytes>::poll_accept_recv(&mut self.quic, context);
        if let Poll::Ready(Ok(_)) = accepted
            && let Some(opened) = self.opened.take()
        {
            let _ = opened.send(());
        }
        accepted
    }

    fn poll_accept_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::BidiStream, ConnectionErrorIncoming>> {
        quic::Connection::<Bytes>::poll_accept_bidi(&mut self.quic, context)
    }

    fn opener(&self) -> Self::OpenStreams {
        quic::Connection::<Bytes>::opener(&self.quic)
    }
}

/// The pitcher's ready tunnel: an HTTP/3 server connection of one window.
pub struct PitcherTunnel {
    pub(crate) window: u64,
    pub(crate) pins: Pins,
    /// When its handshake completed.
    pub(crate) ready: tokio::time::Instant,
    pub(crate) connection: quinn::Connection,
    pub(crate) h3: h3::server::Connection<h3_quinn::Connection, Bytes>,
}

impl PitcherTunnel {
    /// The window whose knock admitted this tunnel.
    pub fn window(&self) -> u64 {
        self.window
    }

    /// The pins of the two tunnel keys the handshake held this tunnel to.
    pub fn pins(&self) -> &Pins {
        &self.pins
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
    pub(crate) pins: Pins,
    /// When its handshake completed.
    pub(crate) ready: tokio::time::Instant,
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

    /// The pins of the two tunnel keys the handshake held this tunnel to.
    pub fn pins(&self) -> &Pins {
        &self.pins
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
