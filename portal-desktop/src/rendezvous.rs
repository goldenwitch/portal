use std::{
    error::Error,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use portal::{RendezvousContext, RendezvousProvider};

pub struct LoopbackRendezvous {
    address: SocketAddr,
    certificate_path: PathBuf,
}

impl LoopbackRendezvous {
    pub fn new(address: SocketAddr, certificate_path: impl AsRef<Path>) -> Self {
        Self {
            address,
            certificate_path: certificate_path.as_ref().to_owned(),
        }
    }
}

impl RendezvousProvider for LoopbackRendezvous {
    type Error = Box<dyn Error + Send + Sync>;

    fn resolve(&self) -> Result<RendezvousContext, Self::Error> {
        Ok(RendezvousContext::new(
            self.address.to_string(),
            "localhost",
            fs::read(&self.certificate_path)?,
        )?)
    }
}
