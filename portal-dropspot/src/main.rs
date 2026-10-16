#![forbid(unsafe_code)]

use std::{error::Error, fs, net::SocketAddr, path::PathBuf, process::ExitCode};

use clap::Parser;
use portal::manifest::{Host, Manifest};
use portal_dropspot::{Dropspot, Settings};

/// Serve a Dropspot over HTTP/3. It prints nothing while it serves.
#[derive(Debug, Parser)]
#[command(name = "portal-dropspot")]
struct Arguments {
    /// A minted community whose settings the Dropspot uses; its `.hash` must sit beside it.
    #[arg(long, value_name = "COMMUNITY")]
    community: Option<PathBuf>,
    /// The community's Dropspot indices to serve, each at its host and well_known_port.
    #[arg(long = "index", value_name = "INDEX", requires = "community")]
    indices: Vec<usize>,
    /// The address to serve at, in place of the listed host; one Dropspot only.
    #[arg(long, value_name = "ADDRESS")]
    bind: Option<SocketAddr>,
    /// Slots, when no community is given.
    #[arg(long, conflicts_with = "community", default_value_t = Settings::default().slots_per_dropspot)]
    slots: usize,
    /// Bytes per slot, when no community is given.
    #[arg(long, conflicts_with = "community", default_value_t = Settings::default().slot_size_bytes)]
    slot_size: usize,
    #[arg(long, conflicts_with = "community", default_value_t = Settings::default().write_path)]
    write_path: String,
    #[arg(long, conflicts_with = "community", default_value_t = Settings::default().read_path)]
    read_path: String,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn run() -> Result<(), Box<dyn Error>> {
    let arguments = Arguments::parse();
    let mut targets = Vec::new();
    let settings = match &arguments.community {
        Some(path) => {
            let hash = path.with_extension("hash");
            let manifest = Manifest::from_files(&fs::read(path)?, &fs::read(&hash)?)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if arguments.indices.is_empty() {
                return Err("--community needs at least one --index".into());
            }
            for index in &arguments.indices {
                let listed = target(&manifest, *index)
                    .ok_or_else(|| format!("the community has no Dropspot index {index}"))?;
                targets.push(listed);
            }
            Settings::of(&manifest.settings().community)
        }
        None => Settings {
            slots_per_dropspot: arguments.slots,
            slot_size_bytes: arguments.slot_size,
            write_path: arguments.write_path,
            read_path: arguments.read_path,
        },
    };
    match (arguments.bind, targets.len()) {
        (Some(bind), 0 | 1) => targets = vec![bind],
        (Some(_), _) => return Err("--bind serves one Dropspot".into()),
        (None, 0) => return Err("give --bind, or --community with --index".into()),
        (None, _) => {}
    }
    if settings.slots_per_dropspot < 2 || settings.slot_size_bytes == 0 {
        return Err("a Dropspot holds at least 2 slots of at least 1 byte".into());
    }

    // Served until `run` returns, inside the runtime.
    let _dropspots = targets
        .into_iter()
        .map(|address| {
            Dropspot::serve(address, settings.clone())
                .map_err(|error| format!("serve {address}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    shutdown().await;
    Ok(())
}

/// The address Dropspot index `index` of `manifest` is served at: its host and the community's
/// `well_known_port`.
fn target(manifest: &Manifest, index: usize) -> Option<SocketAddr> {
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

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("a SIGTERM handler installs");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
