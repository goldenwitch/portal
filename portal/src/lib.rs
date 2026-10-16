#![forbid(unsafe_code)]

mod catcher;
mod connection;
mod dropspot;
mod gate;
mod journal;
mod pitcher;
mod platform;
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
pub use catcher::{CatchTelemetry, Catcher, CatcherState};
pub use connection::{Connection, ConnectionState, End, Local, Lost};
pub use dropspot::{DropspotReader, DropspotWriter, RequestError};
pub use h3;
pub use h3_quinn;
pub use http;
pub use pitcher::{
    PitchTelemetry, Pitcher, PitcherState, Publication, PublicationPhase, PublicationState,
    WriteTelemetry,
};
#[cfg(feature = "manual-clock")]
pub use platform::ManualTime;
pub use platform::{Clock, OsEntropy};
pub use portal_core as core;
pub use portal_core::{
    failure::Failure,
    manifest,
    portal_key::{GROUP_SECRET_BYTES, InvalidPortalKey, PortalKey},
};
pub use quinn;
pub use state::{Observed, Settles, Unreachable};
pub use tunnel::{
    CatcherTunnel, ClientStream, PitcherTunnel, SendRequest, ServerConnection, ServerStream,
};

use portal_core::parameters::Parameters;

/// How many of its own most recent publication ids a Portal remembers after they retire, so its
/// catcher never knocks them while their pitches linger.
const REMEMBERED_PUBLICATIONS: usize = 256;

/// The runtime Portal opened from a secret `portal.key` file.
pub struct Portal {
    key: PortalKey,
    parameters: Parameters,
    clock: Clock,
    open: watch::Sender<bool>,
    publications: Mutex<Vec<Arc<pitcher::PublicationShared>>>,
    published: Mutex<VecDeque<[u8; 32]>>,
}

impl Portal {
    /// Reads and validates `path` before returning a runtime Portal.
    pub fn open(path: impl AsRef<Path>) -> Result<Arc<Self>, PortalOpenError> {
        let file = Zeroizing::new(fs::read(path).map_err(PortalOpenError::Read)?);
        let key = PortalKey::from_file(&file).map_err(PortalOpenError::InvalidPortalKey)?;
        Self::from_key(key).map_err(PortalOpenError::Clock)
    }

    /// A runtime Portal for a turned `PortalKey`.
    pub fn from_key(key: PortalKey) -> Result<Arc<Self>, Error> {
        let clock = Clock::new().map_err(|failure| Error::new(failure, "the system clock"))?;
        Ok(Self::with_clock(key, clock))
    }

    /// A runtime Portal whose protocol schedules run on `clock`.
    #[cfg(feature = "manual-clock")]
    #[doc(hidden)]
    pub fn from_key_with(key: PortalKey, clock: Clock) -> Arc<Self> {
        Self::with_clock(key, clock)
    }

    fn with_clock(key: PortalKey, clock: Clock) -> Arc<Self> {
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

    /// A pitcher reading knocks at each of `addresses`.
    pub fn pitcher(self: &Arc<Self>, addresses: &[std::net::SocketAddr]) -> Result<Pitcher, Error> {
        Pitcher::bind(self, addresses)
    }

    /// A catcher for this Portal's group.
    pub fn catcher(self: &Arc<Self>) -> Catcher {
        Catcher::new(self)
    }

    /// The community's discovery parameters.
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
            self.open.send_replace(false);
            std::mem::take(&mut *publications)
        };
        for publication in publications {
            publication.end(pitcher::PublicationPhase::Retired);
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

    /// Whether `id` is one of this Portal's own publications: any active one, or one of the most
    /// recent retired ones whose pitches may linger.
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

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Self::new(failure, "")
    }
}

#[derive(Debug)]
pub enum PortalOpenError {
    Read(std::io::Error),
    InvalidPortalKey(InvalidPortalKey),
    Clock(Error),
}

impl fmt::Display for PortalOpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "could not read portal.key: {error}"),
            Self::InvalidPortalKey(error) => write!(formatter, "invalid portal.key: {error}"),
            Self::Clock(error) => write!(formatter, "{error}"),
        }
    }
}

impl StdError for PortalOpenError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            Self::InvalidPortalKey(_) => None,
            Self::Clock(error) => Some(error),
        }
    }
}
