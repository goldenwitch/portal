//! The Portal runtime library.
//!
//! The specification ends a rendezvous with a ready tunnel (Step 12): an
//! HTTP/3 connection over QUIC whose two ends are pinned by the knock, and a
//! time agreement that bounds its life. Portal adds nothing to that
//! connection; this section says how the library interprets it.
//!
//! # Tunnel streams
//!
//! - The catcher is the HTTP/3 client and the pitcher is the server. The
//!   catcher opens request streams; the pitcher answers them. Neither side
//!   needs another channel, because HTTP/3 already carries any number of
//!   independent, ordered, flow-controlled bidirectional streams.
//! - One request stream is one application exchange. Its method, path,
//!   headers, and body belong to the application; Portal reserves only the
//!   two time-exchange requests that precede it, and it adds no headers,
//!   framing, identifiers, or replay protection of its own.
//! - Every request on the connection comes from the peer whose pinned key
//!   holds it, a member of the group that observed the window. That is the
//!   only authorization Portal provides; deciding what a request may do,
//!   whether to run it more than once, and in what order, is the
//!   application's.
//! - Once the time exchange completes, the connection belongs to the
//!   application, and nothing Portal checks reaches past that point: what the
//!   peer sends is the peer's choice. The library only acts on its own end:
//!   it keeps the connection alive with QUIC PINGs while the application
//!   holds the tunnel, and closes it when the application lets it go or its
//!   `Portal` retires. A tunnel the application stops holding times out
//!   after `idle_timeout_seconds` of silence. The agreement is exposed so the
//!   application can read and send times on the shared clock.
//! - Closing a stream ends one exchange; closing the connection ends the
//!   tunnel. A new tunnel needs a new knock.
//!
//! # Lifetimes
//!
//! - A publication retires when it expires, when its owner retires or drops
//!   it, or when its `Portal` retires. Retiring stops its rounds and fails any
//!   tunnel of its windows that is not yet ready; a ready tunnel lives on
//!   until it closes or goes idle.
//! - A `Portal` retires when it is closed or replaced by one opened from
//!   another `portal.key`. Retiring retires its publications, abandons its
//!   pending knocks and handshakes, and closes its tunnels. A retained `Arc`
//!   keeps memory alive but grants no authority.
//! - On failure or close, the library drops the connection's tunnel key and
//!   clears the secret buffers it owns. A request already given to the
//!   application may still be running; cancelling it is the application's
//!   choice.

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
