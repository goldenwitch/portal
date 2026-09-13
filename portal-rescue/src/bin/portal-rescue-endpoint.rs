#![forbid(unsafe_code)]

use std::{error::Error, net::SocketAddr, path::PathBuf};

use portal_desktop::{run_rescue_endpoint_with_address, BoardConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "Rustls crypto provider was already installed")?;
    let mut arguments = std::env::args().skip(1);
    let listen: SocketAddr = arguments
        .next()
        .ok_or("listen address is required")?
        .parse()?;
    let cert_path = PathBuf::from(arguments.next().ok_or("certificate path is required")?);
    let mut remaining: Vec<String> = arguments.collect();
    let rendezvous_address =
        if remaining.len() >= 2 && remaining[remaining.len() - 2] == "--announce" {
            let address = remaining
                .pop()
                .ok_or("--announce needs an address")?
                .parse()?;
            remaining.pop();
            address
        } else {
            listen
        };
    if remaining.iter().any(|argument| argument == "--announce") {
        return Err("--announce must be the final option".into());
    }
    let (board, composition) =
        match remaining.as_slice() {
            [composition] => (None, PathBuf::from(composition)),
            [board_address, board_certificate, composition] => (
                Some(BoardConfig::new(
                    board_address.parse()?,
                    PathBuf::from(board_certificate),
                )),
                PathBuf::from(composition),
            ),
            _ => return Err(
                "usage: portal-rescue-endpoint LISTEN CERT [BOARD_ADDRESS BOARD_CERT] COMPOSITION"
                    .into(),
            ),
        };

    run_rescue_endpoint_with_address(listen, rendezvous_address, &cert_path, board, &composition)
        .await
}
