#![forbid(unsafe_code)]

use std::{error::Error, fmt, fs, path::Path, sync::Arc};

use zeroize::Zeroizing;

pub use portal_core::{
    manifest,
    portal_key::{GROUP_SECRET_BYTES, InvalidPortalKey, PortalKey},
};

/// The runtime Portal opened from a secret `portal.key` file.
#[derive(Debug)]
pub struct Portal {
    key: PortalKey,
}

impl Portal {
    /// Reads and validates `path` before returning a runtime Portal.
    pub fn open(path: impl AsRef<Path>) -> Result<Arc<Self>, PortalOpenError> {
        let file = Zeroizing::new(fs::read(path).map_err(PortalOpenError::Read)?);
        let key = PortalKey::from_file(&file).map_err(PortalOpenError::InvalidPortalKey)?;
        Ok(Arc::new(Self { key }))
    }

    pub fn key(&self) -> &PortalKey {
        &self.key
    }
}

#[derive(Debug)]
pub enum PortalOpenError {
    Read(std::io::Error),
    InvalidPortalKey(InvalidPortalKey),
}

impl fmt::Display for PortalOpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "could not read portal.key: {error}"),
            Self::InvalidPortalKey(error) => write!(formatter, "invalid portal.key: {error}"),
        }
    }
}

impl Error for PortalOpenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            Self::InvalidPortalKey(_) => None,
        }
    }
}
