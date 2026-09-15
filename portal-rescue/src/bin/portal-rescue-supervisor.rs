#![forbid(unsafe_code)]

use std::error::Error;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    portal_rescue::supervisor::run().await
}
