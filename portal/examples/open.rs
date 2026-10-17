//! A portal as a pipe between standard input and standard output:
//!
//! ```sh
//! echo hello | cargo run -p portal --example open -- portal.key --listen 192.0.2.10:7000
//! ```
//!
//! It needs the community's Dropspots running, and reports to standard error, ending with the
//! pipe's final state.

use std::{
    error::Error, net::SocketAddr, path::Path, path::PathBuf, process::ExitCode, time::Duration,
};

use clap::Parser;
use portal::{End, Portal};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Parser)]
struct Arguments {
    #[arg(value_name = "KEY")]
    key: PathBuf,
    /// An address to read knocks at; repeat for more.
    #[arg(long, value_name = "ADDRESS", required = true)]
    listen: Vec<SocketAddr>,
    /// An address to publish, where knocks reach a listening address; the listening
    /// addresses by default. A portal behind address translation publishes its public one.
    #[arg(long, value_name = "ADDRESS")]
    advertise: Vec<SocketAddr>,
    /// Give up when the pipe has not ended after this many seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 600)]
    timeout: u64,
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let runtime = tokio::runtime::Runtime::new().expect("a runtime builds");
    let opened = runtime.block_on(open(
        &arguments.key,
        &arguments.listen,
        arguments.advertise,
        Duration::from_secs(arguments.timeout),
    ));
    // A read of standard input cannot be cancelled; the process ends without it.
    runtime.shutdown_background();
    match opened {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Opens the portal, writes standard input into it, and writes what comes out of it to
/// standard output, until both have ended and the pipe has. Reports go to standard error.
async fn open(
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

    // The example's only clock: the user's deadline.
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
