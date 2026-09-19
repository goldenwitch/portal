#![forbid(unsafe_code)]

use std::{error::Error, net::SocketAddr};

use clap::Parser;
use portal::InMemoryBoard;

#[derive(Debug, Parser)]
#[command(name = "portal-board-reference")]
struct Arguments {
    #[arg(value_name = "ADDRESS", default_value = "0.0.0.0:4646")]
    listen: SocketAddr,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let arguments = Arguments::parse();
    portal_board_server::run(arguments.listen, InMemoryBoard::new()).await
}
