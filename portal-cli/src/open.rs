//! `open`: a portal as a pipe between standard input and standard output.

use std::{error::Error, net::SocketAddr, path::Path, time::Duration};

use portal::{End, Portal};
use tokio::io::AsyncWriteExt;

/// Opens the portal, writes standard input into it, and writes what comes out of it to
/// standard output, until both have ended and the pipe has. Reports go to standard error.
pub(super) async fn open(
    key: &Path,
    listen: &[SocketAddr],
    advertise: Vec<SocketAddr>,
    timeout: Duration,
) -> Result<(), Box<dyn Error>> {
    let portal = Portal::open(key)?;
    let mut connection = portal.connect(listen, advertise)?;
    let mut state = connection.state();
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

    // The command's only clock: the user's deadline.
    #[expect(
        clippy::disallowed_methods,
        reason = "--timeout is the user's deadline"
    )]
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let carried = {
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
        tokio::select! {
            carried = async { tokio::try_join!(input, output) } => Some(carried),
            () = &mut deadline => None,
        }
    };
    let mut timed_out = carried.is_none();
    match carried {
        Some(Ok(_)) => connection.close(),
        _ => connection.abort(),
    }
    // Aborting cuts the pipe's grace short, so the second wait lasts at most until the writes
    // still in flight pass their request deadline.
    let report = tokio::select! {
        report = state.settled() => report,
        () = &mut deadline => {
            timed_out = true;
            connection.abort();
            state.settled().await
        }
    };
    match (carried, report.ended()) {
        (Some(Ok(_)), Some(End::Delivered)) => {
            eprintln!("Closed: {report:?}");
            Ok(())
        }
        _ if timed_out => Err(format!(
            "the pipe did not end within {} s: {report:?}",
            timeout.as_secs()
        )
        .into()),
        (Some(Err(error)), _) => Err(format!("{error}: {report:?}").into()),
        (_, end) => Err(format!("the pipe ended {end:?}: {report:?}").into()),
    }
}
