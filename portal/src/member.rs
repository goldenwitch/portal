// SPDX-License-Identifier: BUSL-1.1
//! A member of a group, which opens portals and plays the roles of a rendezvous.

use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex},
};

use portal_core::parameters::Parameters;

#[cfg(feature = "testing")]
use crate::{Catcher, catcher};
use crate::{Clock, PortalKey, net::Net, pitcher};
#[cfg(any(test, feature = "testing"))]
use crate::{Error, Pitcher};

/// How many of its own most recent publication ids a member remembers, from when it publishes
/// each, so its catcher never knocks one of those while its pitches linger.
const REMEMBERED_PUBLICATIONS: usize = 256;

/// A member of a group: one turned `portal.key`. `open` opens a portal to another member, as
/// `Portal::open` does. Applications open portals with `Portal::open`; a test reaches a member
/// through `testing`, for a clock it moves or the network in memory, and for the steps of a
/// rendezvous one at a time: `pitcher` writes to the Dropspots and answers knocks, and `catcher`
/// reads them and knocks.
pub struct Member {
    pub(crate) key: PortalKey,
    pub(crate) parameters: Parameters,
    pub(crate) clock: Clock,
    /// Where its sockets bind: the operating system's network, or a test's network in memory.
    pub(crate) net: Net,
    pub(crate) publications: Mutex<Vec<Arc<pitcher::PublicationShared>>>,
    pub(crate) published: Mutex<VecDeque<[u8; 32]>>,
}

impl Member {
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

    #[cfg(feature = "testing")]
    pub fn key(&self) -> &PortalKey {
        &self.key
    }

    #[cfg(any(test, feature = "testing"))]
    /// A pitcher reading knocks at each of `addresses`, where it binds a UDP socket.
    pub fn pitcher(self: &Arc<Self>, addresses: &[std::net::SocketAddr]) -> Result<Pitcher, Error> {
        Pitcher::bind(self, addresses, None)
    }

    #[cfg(feature = "testing")]
    /// A catcher for this member's group.
    pub fn catcher(self: &Arc<Self>) -> Catcher {
        Catcher::new(self, None, catcher::Keys::group())
    }

    #[cfg(feature = "testing")]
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
