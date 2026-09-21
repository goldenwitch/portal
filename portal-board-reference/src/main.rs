#![forbid(unsafe_code)]

use std::{error::Error, net::SocketAddr};

use clap::Parser;
use portal::BoardEndpoint;

#[derive(Debug, Parser)]
#[command(name = "portal-board-reference")]
struct Arguments {
    #[arg(value_name = "ADDRESS", default_value = "0.0.0.0:4646")]
    listen: SocketAddr,
    #[arg(long, value_name = "INDEX", default_value_t = 0)]
    endpoint: usize,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let arguments = Arguments::parse();
    let endpoint = BoardEndpoint::from_index(arguments.endpoint).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "board endpoint index must be in 0..16",
        )
    })?;
    portal_board_server::run(arguments.listen, endpoint).await
}
