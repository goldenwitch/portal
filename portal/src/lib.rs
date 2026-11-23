#![forbid(unsafe_code)]

mod catcher;
mod connection;
mod dropspot;
mod gate;
mod pitcher;
mod platform;
mod scrivener;
mod state;
pub mod transport;
mod tunnel;

use std::{
    collections::VecDeque,
    error::Error as StdError,
    fmt, fs,
    path::Path,
    sync::{Arc, Mutex},
};

use tokio::sync::watch;
use zeroize::Zeroizing;

pub use bytes;
pub use catcher::{CatchTelemetry, Catcher, CatcherState, CatcherStatus};
pub use connection::{
    Connection, ConnectionState, ConnectionStatus, End, Find, Local, Lost, Progress,
};
pub use dropspot::{DropspotReader, DropspotWriter, RequestError};
pub use h3;
pub use h3_quinn;
pub use http;
pub use pitcher::{
    PitchTelemetry, Pitcher, PitcherState, PitcherStatus, Publication, PublicationState,
    PublicationStatus, WriteTelemetry,
};
#[cfg(feature = "manual-clock")]
pub use platform::ManualTime;
pub use platform::{Clock, OsEntropy};
pub use portal_core as core;
pub use portal_core::{
    failure::Failure,
    manifest,
    portal_key::{GROUP_SECRET_BYTES, PortalKey},
};
pub use quinn;
pub use state::{Contract, Event, Observed, Status, Unreachable};
pub use tunnel::{CatcherTunnel, PitcherTunnel, SendRequest, ServerStream};

use portal_core::parameters::Parameters;

/// How many of its own most recent publication ids a Portal remembers, from when it publishes
/// each, so its catcher never knocks one of those while its pitches linger.
const REMEMBERED_PUBLICATIONS: usize = 256;

/// A member's Portal. `open` turns a key and opens a pipe to another member in one call. A
/// turned Portal can also `connect` a pipe, or play one role of a rendezvous with `pitcher` or
/// `catcher`.
pub struct Portal {
    key: PortalKey,
    parameters: Parameters,
    clock: Clock,
    open: watch::Sender<bool>,
    publications: Mutex<Vec<Arc<pitcher::PublicationShared>>>,
    published: Mutex<VecDeque<[u8; 32]>>,
}

impl Portal {
    /// Turns the `portal.key` at `path` (Step 3).
    pub fn turn(path: impl AsRef<Path>) -> Result<Arc<Self>, Error> {
        let invalid = |detail: String| Error::new(Failure::InvalidPortalKey, detail);
        let file = fs::read(path).map_err(|error| invalid(format!("read portal.key: {error}")))?;
        let key = PortalKey::from_file(&Zeroizing::new(file))
            .map_err(|error| invalid(error.to_string()))?;
        Self::from_key(key)
    }

    /// A runtime Portal for a turned `PortalKey`.
    pub fn from_key(key: PortalKey) -> Result<Arc<Self>, Error> {
        let clock = Clock::new().map_err(|failure| Error::new(failure, "the system clock"))?;
        Ok(Self::from_key_with(key, clock))
    }

    /// A runtime Portal whose portal clock is `clock`. Hidden: outside this crate, only the
    /// tests' `Clock::manual` makes a clock to pass.
    #[doc(hidden)]
    pub fn from_key_with(key: PortalKey, clock: Clock) -> Arc<Self> {
        Arc::new(Self {
            parameters: Parameters::of(key.manifest()),
            key,
            clock,
            open: watch::channel(true).0,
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

    /// A catcher for this Portal's group.
    pub fn catcher(self: &Arc<Self>) -> Catcher {
        Catcher::new(self, None, catcher::Keys::group())
    }

    /// The community's core parameters and its composition.
    pub fn parameters(&self) -> &Parameters {
        &self.parameters
    }

    /// Whether the Portal has not been retired.
    pub fn is_open(&self) -> bool {
        *self.open.borrow()
    }

    /// Resolves once the Portal is retired.
    pub(crate) async fn retired(&self) {
        let mut open = self.open.subscribe();
        let _ = open.wait_for(|open| !open).await;
    }

    /// Retires the Portal: every publication it holds, its catchers, and every handshake not
    /// yet complete. Completed tunnels keep working.
    pub fn retire(&self) {
        let publications = {
            let mut publications = self.publications.lock().expect("publication lock");
            // Closed under the lock `publish_with` holds while it checks `is_open`, so no
            // publication joins the list after it is taken.
            self.open.send_replace(false);
            std::mem::take(&mut *publications)
        };
        for publication in publications {
            publication.end(self, PublicationStatus::Retired);
        }
    }

    /// Records one of this Portal's publication ids.
    pub(crate) fn record_publication(&self, id: [u8; 32]) {
        let mut published = self.published.lock().expect("publication lock");
        if published.len() == REMEMBERED_PUBLICATIONS {
            published.pop_front();
        }
        published.push_back(id);
    }

    /// Whether `id` is one of this Portal's own publications, active or remembered.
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

impl fmt::Debug for Portal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Portal")
            .field("key", &self.key)
            .field("open", &self.is_open())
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
