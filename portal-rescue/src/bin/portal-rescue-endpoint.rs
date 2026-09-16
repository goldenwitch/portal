#![forbid(unsafe_code)]

use std::{error::Error, net::SocketAddr, path::PathBuf};

use clap::Parser;
use portal_desktop::run_rescue_endpoint_with_address_and_completion_marker;

#[derive(Debug, Parser)]
#[command(name = "portal-rescue-endpoint")]
struct Arguments {
    #[arg(value_name = "LISTEN")]
    listen: SocketAddr,
    #[arg(value_name = "CERTIFICATE")]
    certificate: PathBuf,
    #[arg(long, value_name = "PATH")]
    board_certificate: Option<PathBuf>,
    #[arg(value_name = "COMPOSITION")]
    composition: PathBuf,
    #[arg(long, value_name = "ADDRESS")]
    announce: Option<SocketAddr>,
    #[arg(long, value_name = "PATH")]
    completion_marker: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "Rustls crypto provider was already installed")?;
    let arguments = Arguments::parse();
    let rendezvous_address = arguments.announce.unwrap_or(arguments.listen);

    run_rescue_endpoint_with_address_and_completion_marker(
        arguments.listen,
        rendezvous_address,
        &arguments.certificate,
        arguments.board_certificate.as_deref(),
        &arguments.composition,
        arguments.completion_marker.as_deref(),
    )
    .await
}
