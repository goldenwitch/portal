// SPDX-License-Identifier: BUSL-1.1
#![forbid(unsafe_code)]

// The catcher, the Dropspot caller, the pitcher, and the tunnels show their own API only through
// `testing`; without it, what a session does not use of them goes unread.
#[cfg_attr(not(feature = "testing"), allow(dead_code))]
mod book;
mod catcher;
#[cfg_attr(not(feature = "testing"), allow(dead_code))]
mod dropspot;
mod gate;
mod member;
mod net;
mod pipe;
#[cfg_attr(not(feature = "testing"), allow(dead_code))]
mod pitcher;
mod platform;
mod scrivener;
mod state;
mod stream;
#[cfg(feature = "testing")]
pub mod testing;
mod transport;
#[cfg_attr(not(feature = "testing"), allow(dead_code))]
mod tunnel;

use std::{error::Error as StdError, fmt, fs, path::Path};

use zeroize::Zeroizing;

// An application's API: turn a key, open a portal at its surface, watch its session, and carry
// streams.
pub use catcher::CatchTelemetry;
pub use pipe::{End, Local, NotStarted, Portal, PortalState, PortalStatus, Progress, Surface};
pub use pitcher::{PitchTelemetry, WriteTelemetry};
pub use portal_core as core;
pub use portal_core::{
    extensions::{Extension, Extensions},
    failure::Failure,
    manifest,
    portal_key::{GROUP_SECRET_BYTES, PortalKey},
};
pub use state::{Contract, Event, Observed, Status, Unreachable};
pub use stream::{Ending, Opener, PortalStream, StreamId};

// What serving a Dropspot needs: its TLS, as the Protocol block fixes it (Step 6), and secure
// entropy for the slot each write replaces.
pub use platform::OsEntropy;
pub use transport::dropspot_server;

// The parts the application's API is built from, which only `testing` shows outside the crate.
pub(crate) use catcher::Catcher;
pub(crate) use member::Member;
pub(crate) use pitcher::{Pitcher, Publication, PublicationState, PublicationStatus};
pub(crate) use platform::Clock;
pub(crate) use tunnel::{CatcherTunnel, PitcherTunnel, SendRequest};

/// Turns the `portal.key` at `path` (Step 3): reads it and checks every field, before anything
/// touches the network, failing only with `InvalidPortalKey`. `PortalKey::from_file` turns a
/// key already in memory.
pub fn turn(path: impl AsRef<Path>) -> Result<PortalKey, Error> {
    let invalid = |detail: String| Error::new(Failure::InvalidPortalKey, detail);
    let file = fs::read(path).map_err(|error| invalid(format!("read portal.key: {error}")))?;
    PortalKey::from_file(&Zeroizing::new(file)).map_err(|error| invalid(error.to_string()))
}

/// A local failure: its category from the trust contract, and what failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    failure: Failure,
    detail: String,
}

impl Error {
    pub fn new(failure: Failure, detail: impl Into<String>) -> Self {
        Self {
            failure,
            detail: detail.into(),
        }
    }

    pub fn failure(&self) -> Failure {
        self.failure
    }

    pub(crate) fn tunnel(error: impl fmt::Display) -> Self {
        Self::new(Failure::InvalidState, format!("tunnel: {error}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.failure, self.detail)
    }
}

impl StdError for Error {}
