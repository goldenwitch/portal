#![forbid(unsafe_code)]

use std::{error::Error, net::SocketAddr};

use clap::Parser;
use portal::DropspotEndpoint;

#[derive(Debug, Parser)]
#[command(name = "portal-dropspot-reference")]
struct Arguments {
    #[arg(value_name = "ADDRESS", default_value = "0.0.0.0:4646")]
    listen: SocketAddr,
    #[arg(long, value_name = "INDEX", default_value_t = 0)]
    endpoint: usize,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let arguments = Arguments::parse();
    let endpoint = DropspotEndpoint::from_index(arguments.endpoint).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "dropspot endpoint index must be in 0..16",
        )
    })?;
    portal_dropspot_server::run(arguments.listen, endpoint).await
}
