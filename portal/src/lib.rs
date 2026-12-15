// SPDX-License-Identifier: BUSL-1.1
#![forbid(unsafe_code)]

mod catcher;
mod dropspot;
mod gate;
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

use std::{
    collections::VecDeque,
    error::Error as StdError,
    fmt, fs,
    path::Path,
    sync::{Arc, Mutex},
};

use zeroize::Zeroizing;

pub use bytes;
pub use catcher::{CatchTelemetry, Catcher, CatcherState, CatcherStatus};
pub use dropspot::{DropspotReader, DropspotWriter, RequestError};
pub use h3;
pub use h3_quinn;
pub use http;
pub use pipe::{End, Find, Local, Portal, PortalState, PortalStatus, Progress};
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

use net::Net;
use portal_core::parameters::Parameters;

/// How many of its own most recent publication ids a member remembers, from when it publishes
/// each, so its catcher never knocks one of those while its pitches linger.
const REMEMBERED_PUBLICATIONS: usize = 256;

/// A member of a group: one turned `portal.key`. `connect` opens a portal to another member,
/// which `Portal::open` does from the key file in one call, and `pitcher` and `catcher` play
/// one role of a rendezvous.
pub struct Member {
    key: PortalKey,
    parameters: Parameters,
    clock: Clock,
    /// Where its sockets bind: the operating system's network, or a test's network in memory.
    net: Net,
    publications: Mutex<Vec<Arc<pitcher::PublicationShared>>>,
    published: Mutex<VecDeque<[u8; 32]>>,
}

impl Member {
    /// Turns the `portal.key` at `path` (Step 3).
    pub fn turn(path: impl AsRef<Path>) -> Result<Arc<Self>, Error> {
        let invalid = |detail: String| Error::new(Failure::InvalidPortalKey, detail);
        let file = fs::read(path).map_err(|error| invalid(format!("read portal.key: {error}")))?;
        let key = PortalKey::from_file(&Zeroizing::new(file))
            .map_err(|error| invalid(error.to_string()))?;
        Ok(Self::from_key(key))
    }

    /// A member for a turned `PortalKey`.
    pub fn from_key(key: PortalKey) -> Arc<Self> {
        Self::build(key, Clock::new(), Net::Os)
    }

    /// A member whose portal clock is `clock`, such as one from `Clock::manual`, which moves
    /// only when a test moves it. Its sockets bind on the operating system's network.
    #[cfg(feature = "testing")]
    pub fn from_key_with(key: PortalKey, clock: Clock) -> Arc<Self> {
        Self::build(key, clock, Net::Os)
    }

    pub(crate) fn build(key: PortalKey, clock: Clock, net: Net) -> Arc<Self> {
        Arc::new(Self {
            parameters: Parameters::of(key.manifest()),
            key,
            clock,
            net,
            publications: Mutex::new(Vec::new()),
            published: Mutex::new(VecDeque::new()),
        })
    }

    pub fn key(&self) -> &PortalKey {
        &self.key
    }

    /// A pitcher reading knocks at each of `addresses`, where it binds a UDP socket.
    pub fn pitcher(self: &Arc<Self>, addresses: &[std::net::SocketAddr]) -> Result<Pitcher, Error> {
        Pitcher::bind(self, addresses, None)
    }

    /// A catcher for this member's group.
    pub fn catcher(self: &Arc<Self>) -> Catcher {
        Catcher::new(self, None, catcher::Keys::group())
    }

    /// The community's core parameters and its composition.
    pub fn parameters(&self) -> &Parameters {
        &self.parameters
    }

    /// Records one of this member's publication ids.
    pub(crate) fn record_publication(&self, id: [u8; 32]) {
        let mut published = self.published.lock().expect("publication lock");
        if published.len() == REMEMBERED_PUBLICATIONS {
            published.pop_front();
        }
        published.push_back(id);
    }

    /// Whether `id` is one of this member's own publications, active or remembered.
    pub(crate) fn published(&self, id: &[u8; 32]) -> bool {
        let active = self.publications.lock().expect("publication lock");
        active.iter().any(|publication| &publication.id == id)
            || self
                .published
                .lock()
                .expect("publication lock")
                .contains(id)
    }
}

impl fmt::Debug for Member {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Member")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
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
