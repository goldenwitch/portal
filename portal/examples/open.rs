// SPDX-License-Identifier: BUSL-1.1
//! A portal as a pipe between standard input and standard output: each side opens one stream and
//! writes standard input to it, and copies the stream its peer opened to standard output.
//! `--listen` has it be found, `--catch` has it look for its peer, and it can do both:
//!
//! ```sh
//! echo hello | cargo run -p portal --example open -- portal.key --listen 192.0.2.10:7000
//! cargo run -p portal --example open -- portal.key --catch
//! ```
//!
//! It needs the community's Dropspots running, and reports to standard error, ending with the
//! session's final state.

use std::{
    error::Error, io, net::SocketAddr, path::Path, path::PathBuf, process::ExitCode, time::Duration,
};

use clap::Parser;
use portal::{End, Find, Portal};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Parser)]
struct Arguments {
    #[arg(value_name = "KEY")]
    key: PathBuf,
    /// Be found: an address to read knocks at; repeat for more.
    #[arg(long, value_name = "ADDRESS", required_unless_present = "catch")]
    listen: Vec<SocketAddr>,
    /// An address to publish, where knocks reach a listening address; the listening
    /// addresses by default. A portal behind address translation publishes its public one.
    #[arg(long, value_name = "ADDRESS", requires = "listen")]
    advertise: Vec<SocketAddr>,
    /// Look for the peer.
    #[arg(long)]
    catch: bool,
    /// Give up when the session has not ended after this many seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 600)]
    timeout: u64,
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let runtime = tokio::runtime::Runtime::new().expect("a runtime builds");
    let find = match (arguments.listen.is_empty(), arguments.catch) {
        (true, _) => Find::catch(),
        (false, false) => Find::pitch(&arguments.listen).advertise(arguments.advertise),
        (false, true) => Find::pitch(&arguments.listen)
            .advertise(arguments.advertise)
            .and(Find::catch()),
    };
    let opened = runtime.block_on(open(
        &arguments.key,
        find,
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

/// Carries both directions until each has ended and the session has.
async fn open(key: &Path, find: Find, timeout: Duration) -> Result<(), Box<dyn Error>> {
    let portal = Portal::open(key, find)?;
    let mut state = portal.state();
    if !portal.local_addresses().is_empty() {
        eprintln!(
            "Listening at {}",
            portal
                .local_addresses()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        );
    }

    // The example's only clock: the user's deadline.
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let carried = {
        // This side's stream carries standard input; the peer reads it and writes nothing back.
        let input = async {
            let mut ours = portal.open_stream().await?;
            tokio::io::copy(&mut tokio::io::stdin(), &mut ours).await?;
            ours.shutdown().await
        };
        // The peer's stream carries its standard input to standard output.
        let output = async {
            let mut theirs = portal.accept_stream().await.ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "the session ended first")
            })?;
            theirs.shutdown().await?;
            let mut stdout = tokio::io::stdout();
            tokio::io::copy(&mut theirs, &mut stdout).await?;
            stdout.flush().await
        };
        tokio::select! {
            carried = async { tokio::try_join!(input, output) } => Some(carried),
            () = &mut deadline => None,
        }
    };
    let mut timed_out = carried.is_none();
    match carried {
        Some(Ok(_)) => portal.close(),
        _ => portal.abort(),
    }
    // Once aborted, the session settles by the time the writes still in flight pass their request
    // deadline.
    let report = tokio::select! {
        report = state.settled() => report,
        () = &mut deadline => {
            timed_out = true;
            portal.abort();
            state.settled().await
        }
    };
    match (carried, report.ended()) {
        (Some(Ok(_)), Some(End::Delivered)) => {
            eprintln!("Closed: {report:?}");
            Ok(())
        }
        _ if timed_out => Err(format!(
            "the session did not end within {} s: {report:?}",
            timeout.as_secs()
        )
        .into()),
        (Some(Err(error)), _) => Err(format!("{error}: {report:?}").into()),
        (_, end) => Err(format!("the session ended {end:?}: {report:?}").into()),
    }
}
