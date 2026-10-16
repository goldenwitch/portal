//! `pitch` and `catch`: one rendezvous from the command line, carrying an HTTP/3 echo.

use std::{error::Error, net::SocketAddr, path::Path, time::Duration};

use portal::{
    Catcher, PitcherTunnel, Portal,
    bytes::{Buf, Bytes},
    http::{Request, Response},
};

/// Publishes `advertise` (the bound addresses by default) and answers every request over each
/// tunnel with its method, path, and body, until `tunnels` tunnels have closed.
pub(super) async fn pitch(
    key: &Path,
    listen: &[SocketAddr],
    advertise: Vec<SocketAddr>,
    tunnels: Option<u64>,
) -> Result<(), Box<dyn Error>> {
    let portal = Portal::open(key)?;
    let pitcher = portal.pitcher(listen)?;
    let advertise = if advertise.is_empty() {
        pitcher.local_addresses().to_vec()
    } else {
        advertise
    };
    if advertise
        .iter()
        .any(|address| address.ip().is_unspecified())
    {
        return Err(
            "a pitcher bound to an unspecified address must --advertise where it is reached".into(),
        );
    }
    let publication = pitcher.publish(advertise.clone())?;
    let parameters = portal.parameters();
    println!(
        "Pitching at {}: a round every {} ms to {} of {} Dropspots",
        list(&advertise),
        parameters.round_period_ms,
        parameters.dropspots_written_per_round,
        parameters.dropspot_count,
    );

    let mut served = tokio::task::JoinSet::new();
    let mut accepted = 0;
    while tunnels.is_none_or(|limit| accepted < limit) {
        let Some(tunnel) = pitcher.accept().await else {
            break;
        };
        accepted += 1;
        println!(
            "Tunnel ready for window {} from {}",
            tunnel.window(),
            tunnel.remote_address()
        );
        served.spawn(echo(tunnel));
    }
    while let Some(result) = served.join_next().await {
        result??;
    }
    println!(
        "Pitcher done: {:?}; {:?}",
        publication.telemetry(),
        pitcher.telemetry()
    );
    Ok(())
}

async fn echo(mut tunnel: PitcherTunnel) -> Result<(), portal::Error> {
    while let Some((request, mut stream)) = tunnel.next_request().await? {
        let body = async {
            let mut body = Vec::new();
            while let Some(mut chunk) = stream.recv_data().await? {
                while chunk.has_remaining() {
                    let piece = chunk.chunk();
                    body.extend_from_slice(piece);
                    let length = piece.len();
                    chunk.advance(length);
                }
            }
            let reply = format!(
                "{} {} {}",
                request.method(),
                request.uri().path(),
                String::from_utf8_lossy(&body)
            );
            stream
                .send_response(
                    Response::builder()
                        .status(200)
                        .body(())
                        .expect("a response"),
                )
                .await?;
            stream.send_data(Bytes::from(reply)).await?;
            stream.finish().await
        };
        body.await.map_err(|error| {
            portal::Error::new(portal::Failure::InvalidState, error.to_string())
        })?;
    }
    Ok(())
}

/// Catches a pitcher of the group, sends `message` through the tunnel, and prints the reply.
pub(super) async fn catch(
    key: &Path,
    message: &str,
    timeout: Duration,
) -> Result<(), Box<dyn Error>> {
    let portal = Portal::open(key)?;
    let catcher = Catcher::new(&portal);
    println!(
        "Catching with {} read loops over {} Dropspots",
        portal.parameters().dropspots_read_per_poll,
        portal.parameters().dropspot_count,
    );
    let tunnel = match tokio::time::timeout(timeout, catcher.catch()).await {
        Ok(tunnel) => tunnel?,
        Err(_) => {
            return Err(format!(
                "no rendezvous within {} s: {:?}",
                timeout.as_secs(),
                catcher.telemetry()
            )
            .into());
        }
    };
    println!(
        "Tunnel ready for window {} at {}",
        tunnel.window(),
        tunnel.remote_address()
    );

    let mut sender = tunnel.sender();
    let request = Request::builder()
        .method("POST")
        .uri(format!("https://{}/echo", tunnel.remote_address()))
        .body(())?;
    let mut stream = sender.send_request(request).await?;
    stream.send_data(Bytes::from(message.to_owned())).await?;
    stream.finish().await?;
    let response = stream.recv_response().await?;
    let mut body = Vec::new();
    while let Some(mut chunk) = stream.recv_data().await? {
        while chunk.has_remaining() {
            let piece = chunk.chunk();
            body.extend_from_slice(piece);
            let length = piece.len();
            chunk.advance(length);
        }
    }
    println!(
        "Reply {}: {}",
        response.status(),
        String::from_utf8_lossy(&body)
    );
    println!("Catcher done: {:?}", catcher.telemetry());
    tunnel.finish().await;
    Ok(())
}

fn list(addresses: &[SocketAddr]) -> String {
    addresses
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
