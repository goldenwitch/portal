//! `open`: a portal as a pipe between standard input and standard output.

use std::{error::Error, net::SocketAddr, path::Path, time::Duration};

use portal::Portal;
use tokio::io::AsyncWriteExt;

/// Opens the portal, writes standard input into it, and writes what comes out of it to
/// standard output, until both have ended. Reports go to standard error.
pub(super) async fn open(
    key: &Path,
    listen: &[SocketAddr],
    advertise: Vec<SocketAddr>,
    timeout: Duration,
) -> Result<(), Box<dyn Error>> {
    let portal = Portal::open(key)?;
    let mut connection = portal.connect(listen, advertise)?;
    eprintln!(
        "Open at {}; reading {} and writing {} of {} Dropspots",
        connection
            .local_addresses()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        portal.parameters().dropspots_read_per_poll,
        portal.parameters().dropspots_written_per_round,
        portal.parameters().dropspot_count,
    );

    let (mut from_portal, mut into_portal) = tokio::io::split(&mut connection);
    let input = async {
        tokio::io::copy(&mut tokio::io::stdin(), &mut into_portal).await?;
        into_portal.shutdown().await
    };
    let output = async {
        let mut stdout = tokio::io::stdout();
        tokio::io::copy(&mut from_portal, &mut stdout).await?;
        stdout.flush().await
    };
    let carried = tokio::time::timeout(timeout, async { tokio::try_join!(input, output) }).await;
    let telemetry = connection.telemetry();
    match carried {
        Ok(Ok(_)) => {
            connection.close().await?;
            eprintln!("Closed: {telemetry:?}");
            Ok(())
        }
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(format!(
            "the pipe did not end within {} s: {telemetry:?}",
            timeout.as_secs()
        )
        .into()),
    }
}
