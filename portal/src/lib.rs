// SPDX-License-Identifier: BUSL-1.1
#![forbid(unsafe_code)]

mod catcher;
mod dropspot;
mod gate;
mod member;
mod net;
mod pipe;
mod pitcher;
mod platform;
mod scrivener;
mod state;
mod stream;
#[cfg(feature = "testing")]
pub mod testing;
pub mod transport;
mod tunnel;

use std::{error::Error as StdError, fmt, fs, path::Path};

use zeroize::Zeroizing;

pub use bytes;
pub use catcher::{CatchTelemetry, Catcher, CatcherState, CatcherStatus};
pub use dropspot::{DropspotReader, DropspotWriter, RequestError};
pub use h3;
pub use h3_quinn;
pub use http;
pub use pipe::{End, Local, Portal, PortalState, PortalStatus, Progress, Surface};
pub use pitcher::{
    PitchTelemetry, Pitcher, PitcherState, PitcherStatus, Publication, PublicationState,
    PublicationStatus, WriteTelemetry,
};
#[cfg(feature = "testing")]
pub use platform::ManualTime;
pub use platform::{Clock, OsEntropy};
pub use portal_core as core;
pub use portal_core::{
    extensions::{Extension, Extensions},
    failure::Failure,
    manifest,
    portal_key::{GROUP_SECRET_BYTES, PortalKey},
};
pub use quinn;
pub use state::{Contract, Event, Observed, Status, Unreachable};
pub use stream::{Ending, Opener, PortalStream, StreamId};
pub use tunnel::{CatcherTunnel, PitcherTunnel, SendRequest, ServerStream};

pub(crate) use member::Member;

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
