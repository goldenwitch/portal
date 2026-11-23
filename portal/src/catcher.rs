//! The catcher: Step 7's polling, Step 8's opening, Step 9's observing, Step 10's knocks, and
//! Step 11's dial.

use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::Bytes;
use portal_core::{
    entropy::{self, Entropy},
    failure::Failure,
    knock::{KNOCK_BYTES, KnockKey, Pin, Pins},
    manifest::Protocol,
    observe::{Discovery, Observer},
    pitch,
};
use quinn::{EndpointConfig, TokioRuntime};
use tokio::{net::UdpSocket, task::JoinSet, time::Instant};

use crate::{
    Error, OsEntropy, Portal,
    dropspot::DropspotReader,
    pitcher::DiscoveryKey,
    platform::later,
    scrivener::{Scrivener, Tail},
    state::{Cell, Component, Contract, Guard, Observed, Sink, Status, WeakGuard, counts},
    transport::{TunnelKey, unspecified},
    tunnel::{CatcherTunnel, H3_NO_ERROR, tunnel_client},
};

/// A pause after a failed read, so an unreachable Dropspot does not spin a read loop.
const FAILED_READ_PAUSE: Duration = Duration::from_millis(50);

/// The most handed-off windows waiting to be knocked; a newer one drops the oldest.
const DISCOVERY_QUEUE: usize = 64;

/// What the catcher has read, opened, and knocked, recorded only locally.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CatchTelemetry {
    /// Reads written to the journal, each published just before its write.
    pub reads: u64,
    /// Reads that failed, passed their deadline, or drew no Dropspot index; a draw that fails is
    /// also journaled as a failure.
    pub failed_reads: u64,
    /// Journal entries whose every slot was tried.
    pub examined: u64,
    /// Journal entries the full journal dropped before they were examined.
    pub skipped: u64,
    /// Pitches opened, published with the entry they came from before any is observed.
    pub opened: u64,
    /// Windows observed, published before they are handed off.
    pub discoveries: u64,
    /// Discoveries of this Portal's own publications, active or remembered.
    pub own: u64,
    /// Discoveries that waited to be knocked longer than a window is live, if its rounds come
    /// every `round_period_ms`.
    pub stale: u64,
    /// Knocks sent.
    pub knocks: u64,
    /// Knocks not sent because drawing their tunnel key, binding their socket, or sending
    /// failed; each is also journaled as a failure.
    pub failed_knocks: u64,
    /// Knocks answered with a valid reply.
    pub answered: u64,
    /// Handshakes after a valid reply that failed.
    pub failed_dials: u64,
}

counts!(CatchTelemetry {
    reads,
    failed_reads,
    examined,
    skipped,
    opened,
    discoveries,
    own,
    stale,
    knocks,
    failed_knocks,
    answered,
    failed_dials
});

/// What a catcher is doing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CatcherStatus {
    /// No `catch` is running.
    #[default]
    Polling,
    /// A `catch` is knocking.
    Knocking,
    /// A knock was answered: the `catch` is dialing the address that replied.
    Dialing,
    /// The catcher was dropped or its Portal retired, and every task it ran has ended.
    Stopped,
}

impl Status for CatcherStatus {
    fn is_valid(self, to: Self) -> bool {
        matches!(
            (self, to),
            (Self::Polling, Self::Knocking)
                | (Self::Knocking, Self::Dialing)
                | (Self::Dialing, Self::Knocking)
                | (Self::Knocking | Self::Dialing, Self::Polling)
                | (
                    Self::Polling | Self::Knocking | Self::Dialing,
                    Self::Stopped
                )
        )
    }
}

/// A catcher's state. It settles once `Stopped`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CatcherState {
    pub status: CatcherStatus,
    pub catch: CatchTelemetry,
}

impl Contract for CatcherState {
    type Status = CatcherStatus;

    fn status(&self) -> CatcherStatus {
        self.status
    }

    fn set_status(&mut self, status: CatcherStatus) {
        self.status = status;
    }

    fn is_settled(&self) -> bool {
        self.status == CatcherStatus::Stopped
    }
}

impl Component for CatcherState {
    type Counts = CatchTelemetry;

    fn counts(&self) -> &CatchTelemetry {
        &self.catch
    }
}

/// The keys a catcher opens pitches under, read anew for every journal entry.
#[derive(Debug)]
pub(crate) struct Keys {
    /// Whether the group key is one of them.
    pub(crate) group: bool,
    /// Keys beside the group key or in its place, each until it expires if it does.
    pub(crate) others: Vec<(DiscoveryKey, Option<Instant>)>,
}

impl Keys {
    /// The group key alone.
    pub(crate) fn group() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            group: true,
            others: Vec::new(),
        }))
    }

    /// The keys other than the group key that have not expired, dropping those that have.
    fn current(&mut self) -> Vec<DiscoveryKey> {
        let now = Instant::now();
        self.others
            .retain(|(_, expires)| expires.is_none_or(|expires| now < expires));
        self.others.iter().map(|(key, _)| key.clone()).collect()
    }
}

/// Step 10's contact.
struct Contact {
    window: u64,
    address: SocketAddr,
    socket: UdpSocket,
    tunnel_key: TunnelKey,
    pin_p: Pin,
    replied: Instant,
}

/// A handed-off window and when it was handed off, on the portal clock.
type Discovered = (i64, Discovery);

/// The catcher of a Portal. From creation until it is dropped or the Portal retires, it polls,
/// opens, and observes in the background, whatever it has found; `catch` knocks what it
/// observes.
pub struct Catcher {
    portal: Arc<Portal>,
    /// The background's guard, while any of it runs.
    guard: WeakGuard<CatcherState>,
    state: Observed<CatcherState>,
    discoveries: tokio::sync::Mutex<Tail<Discovered>>,
    /// The wait past which a discovery is `stale`.
    stale_after_ms: i64,
    budget: Duration,
    idle: Duration,
    _work: JoinSet<()>,
}

impl Catcher {
    /// `Portal::catcher`, with every counter delta also applied to `sink`.
    pub(crate) fn new(
        portal: &Arc<Portal>,
        sink: Option<Sink<CatchTelemetry>>,
        keys: Arc<Mutex<Keys>>,
    ) -> Self {
        let parameters = portal.parameters;
        let settings = portal.key.manifest().settings();
        let cell = Arc::new(Cell::new(CatcherState::default(), sink));
        let state = cell.observe();
        let guard = Guard::new(cell, CatcherStatus::Stopped);
        let journal = Arc::new(Scrivener::bounded(
            settings.community.journal_entries as usize,
        ));
        let discovered = Arc::new(Scrivener::bounded(DISCOVERY_QUEUE));
        let discoveries = discovered.tail(0);

        let mut work = JoinSet::new();
        let reader = DropspotReader::new(portal.key.manifest());
        for _ in 0..parameters.dropspots_read_per_poll {
            work.spawn(until_retired(
                portal.clone(),
                read_loop(
                    portal.clone(),
                    reader.clone(),
                    journal.clone(),
                    guard.clone(),
                    OsEntropy,
                ),
            ));
        }
        work.spawn(until_retired(
            portal.clone(),
            open_and_observe(portal.clone(), journal, discovered, guard.clone(), keys),
        ));
        let stale_after = (parameters.window_rounds - 1)
            .saturating_mul(parameters.round_period_ms)
            .saturating_add(parameters.knock_lifetime_ms);
        Self {
            portal: portal.clone(),
            guard: guard.downgrade(),
            state,
            discoveries: tokio::sync::Mutex::new(discoveries),
            stale_after_ms: i64::try_from(stale_after).unwrap_or(i64::MAX),
            budget: Duration::from_secs(settings.lifecycle.handshake_budget_seconds),
            idle: Duration::from_secs(settings.lifecycle.idle_timeout_seconds),
            _work: work,
        }
    }

    pub fn state(&self) -> Observed<CatcherState> {
        self.state.clone()
    }

    /// Knocks each discovery as it is handed off, never one of the Portal's own publications,
    /// active or remembered, until one knock is answered and its handshake yields a ready tunnel.
    /// Fails at once once the Portal is retired.
    pub async fn catch(&self) -> Result<CatcherTunnel, Error> {
        let retired = || Error::new(Failure::InvalidState, "the Portal is retired");
        if !self.portal.is_open() {
            return Err(retired());
        }
        let Some(guard) = self.guard.upgrade() else {
            return Err(retired());
        };
        let mut discoveries = self.discoveries.lock().await;
        let catch = Catch::begin(guard);
        let guard = &catch.0;
        let mut knocks = JoinSet::new();
        loop {
            tokio::select! {
                // Retirement first: a buffered discovery is never knocked after it.
                biased;
                () = self.portal.retired() => return Err(retired()),
                Some(knocked) = knocks.join_next(), if !knocks.is_empty() => {
                    let Ok(Some(contact)) = knocked else { continue };
                    transition(guard, CatcherStatus::Dialing, |state| {
                        state.catch.answered += 1;
                    });
                    // One knock is answered: stop knocking while its handshake runs.
                    knocks.abort_all();
                    let dialed = tokio::select! {
                        biased;
                        () = self.portal.retired() => return Err(retired()),
                        dialed = dial(&self.portal, contact, self.budget, self.idle) => dialed,
                    };
                    match dialed {
                        Ok(tunnel) => return Ok(tunnel),
                        Err(error) => {
                            transition(guard, CatcherStatus::Knocking, |state| {
                                state.catch.failed_dials += 1;
                            });
                            guard.fail(error.failure());
                        }
                    }
                }
                (_, discovered) = discoveries.next() => {
                    let waited = self.portal.clock.now_ms().saturating_sub(discovered.0);
                    if waited > self.stale_after_ms {
                        guard.update(|state| state.catch.stale += 1);
                    } else {
                        knocks.spawn(knock(
                            discovered.clone(),
                            self.portal.parameters.protocol,
                            self.budget,
                            guard.clone(),
                        ));
                    }
                }
            }
        }
    }
}

/// A running `catch`: the catcher is `Knocking` or `Dialing` until it returns or is dropped.
struct Catch(Guard<CatcherState>);

impl Catch {
    fn begin(guard: Guard<CatcherState>) -> Self {
        transition(&guard, CatcherStatus::Knocking, |_| {});
        Self(guard)
    }
}

impl Drop for Catch {
    fn drop(&mut self) {
        transition(&self.0, CatcherStatus::Polling, |_| {});
    }
}

/// One `catch` runs at a time, so each of its transitions is valid.
fn transition(
    state: &Cell<CatcherState>,
    to: CatcherStatus,
    change: impl FnOnce(&mut CatcherState),
) {
    let changed = state.transition(to, change);
    debug_assert!(matches!(changed, Ok(true)), "{changed:?}");
}

/// Runs `work` until the Portal retires.
async fn until_retired(portal: Arc<Portal>, work: impl Future<Output = ()>) {
    tokio::select! {
        biased;
        () = portal.retired() => {}
        () = work => {}
    }
}

/// Step 7's `read_loop`, drawing each index from `entropy`.
async fn read_loop(
    portal: Arc<Portal>,
    reader: DropspotReader,
    journal: Arc<Scrivener<(u16, Bytes)>>,
    guard: Guard<CatcherState>,
    mut entropy: impl Entropy,
) {
    while portal.is_open() {
        let index = match entropy::below(&mut entropy, portal.parameters.dropspot_count) {
            Ok(index) => index,
            Err(failure) => {
                guard.update(|state| state.catch.failed_reads += 1);
                guard.fail(failure);
                tokio::time::sleep(FAILED_READ_PAUSE).await;
                continue;
            }
        };
        let y = u16::try_from(index).expect("Dropspot indices fit in U16");
        match reader.read(y).await {
            Ok(blob) => {
                guard.update(|state| state.catch.reads += 1);
                journal.write((y, blob));
            }
            Err(_) => {
                guard.update(|state| state.catch.failed_reads += 1);
                tokio::time::sleep(FAILED_READ_PAUSE).await;
            }
        }
    }
}

/// Step 8's `open_journal` and Step 9's `observe`, in one task, under each of `keys`.
async fn open_and_observe(
    portal: Arc<Portal>,
    journal: Arc<Scrivener<(u16, Bytes)>>,
    discovered: Arc<Scrivener<Discovered>>,
    guard: Guard<CatcherState>,
    keys: Arc<Mutex<Keys>>,
) {
    let community = &portal.key.manifest().settings().community;
    let mut opened = VecDeque::new();
    let mut observer = Observer::new(portal.parameters);
    // From the journal's start, however late this task first runs.
    let mut entries = journal.tail(0);
    let mut last = 0;
    loop {
        let (position, entry) = entries.next().await;
        let skipped = position - last - 1;
        last = position;
        let (opener, held) = (portal.clone(), guard.clone());
        let (group, others) = {
            let mut keys = keys.lock().expect("catcher key lock");
            (keys.group, keys.current())
        };
        let pitches = tokio::task::spawn_blocking(move || {
            let (y, blob) = &*entry;
            let parameters = opener.parameters;
            let keys: Vec<&[u8; 32]> = group
                .then(|| opener.key.group_key())
                .into_iter()
                .chain(others.iter().map(|key| &**key))
                .collect();
            // A pitch opens under one key at most.
            let pitches = blob
                .chunks(parameters.slot_size_bytes)
                .filter_map(|slot| {
                    keys.iter()
                        .find_map(|key| pitch::open(key, *y, slot, &parameters).ok())
                })
                .collect::<Vec<_>>();
            // An abort cannot stop this task, so the catcher stops only once it is done.
            drop(held);
            pitches
        })
        .await
        .unwrap_or_default();
        guard.update(|state| {
            state.catch.examined += 1;
            state.catch.skipped += skipped;
            state.catch.opened += pitches.len() as u64;
        });
        for pitch in pitches {
            if opened.len() as u64 == community.opened_journal_entries {
                opened.pop_front();
            }
            opened.push_back(pitch);
            let entry = opened.back().expect("just appended");
            for discovery in observer.observe(entry, &opened) {
                // The Portal's own windows, active or remembered, are not kept for `catch`: a
                // portal never holds both the publication and the discovery of one rendezvous
                // (`spec/vocabulary.md`, handoffs).
                let own = portal.published(&discovery.publication_id);
                guard.update(|state| {
                    state.catch.discoveries += 1;
                    if own {
                        state.catch.own += 1;
                    }
                });
                if !own {
                    discovered.write((portal.clock.now_ms(), discovery));
                }
            }
        }
    }
}

/// Step 10's `knock(discovery)`.
async fn knock(
    discovered: Arc<Discovered>,
    protocol: Protocol,
    budget: Duration,
    guard: Guard<CatcherState>,
) -> Option<Contact> {
    let (_, discovery) = &*discovered;
    let knock_key = KnockKey::new(&discovery.key, &protocol);
    let mut replies = JoinSet::new();
    for address in discovery.addresses.iter().copied() {
        let (knock_key, guard, window) = (knock_key.clone(), guard.clone(), discovery.w);
        replies.spawn(async move {
            let sent = async {
                let tunnel_key = TunnelKey::generate(protocol.pin).ok()?;
                let socket = UdpSocket::bind(unspecified(address)).await.ok()?;
                socket
                    .send_to(&knock_key.knock(tunnel_key.pin()), address)
                    .await
                    .ok()?;
                Some((tunnel_key, socket))
            };
            let Some((tunnel_key, socket)) = sent.await else {
                guard.update(|state| state.catch.failed_knocks += 1);
                guard.fail(Failure::InvalidState);
                return None;
            };
            guard.update(|state| state.catch.knocks += 1);
            // One byte past a reply, so a longer datagram is seen as too long, not cut to a
            // reply's length.
            let mut buffer = [0; KNOCK_BYTES + 1];
            loop {
                let (length, from) = socket.recv_from(&mut buffer).await.ok()?;
                // Every datagram but a valid reply from the knocked address is ignored.
                if from != address {
                    continue;
                }
                if let Some(pin_p) = knock_key.open_reply(tunnel_key.pin(), &buffer[..length]) {
                    return Some(Contact {
                        window,
                        address,
                        socket,
                        tunnel_key,
                        pin_p,
                        replied: Instant::now(),
                    });
                }
            }
        });
    }
    let first = async {
        while let Some(reply) = replies.join_next().await {
            if let Ok(Some(contact)) = reply {
                return Some(contact);
            }
        }
        None
    };
    tokio::time::timeout(budget, first).await.ok().flatten()
}

/// Step 11's `dial(contact)`.
async fn dial(
    portal: &Portal,
    contact: Contact,
    budget: Duration,
    idle: Duration,
) -> Result<CatcherTunnel, Error> {
    let invalid =
        |error: &dyn std::fmt::Display| Error::new(Failure::InvalidState, error.to_string());
    let socket = contact.socket.into_std().map_err(|error| invalid(&error))?;
    let endpoint = quinn::Endpoint::new(
        EndpointConfig::default(),
        None,
        socket,
        Arc::new(TokioRuntime),
    )
    .map_err(|error| invalid(&error))?;
    let (config, check) = contact.tunnel_key.dial_config(contact.pin_p, idle);
    let pins = Pins {
        catcher: *contact.tunnel_key.pin(),
        pitcher: contact.pin_p,
    };
    let address = contact.address;
    let handshake = async {
        let connection = endpoint
            .connect_with(config, address, &address.ip().to_string())
            .map_err(|error| invalid(&error))?
            .await
            .map_err(|error| Error::new(check.failure(), error.to_string()))?;
        let (sender, driver) = tunnel_client(&connection).await.map_err(Error::tunnel)?;
        Ok::<_, Error>((connection, sender, driver))
    };
    let outcome = tokio::time::timeout_at(later(contact.replied, budget), handshake).await;
    // The tunnel key served this one handshake; it goes whether the handshake completed or not.
    drop(contact.tunnel_key);
    let (connection, sender, driver) =
        outcome.map_err(|_| Error::new(Failure::DeadlineExceeded, "handshake"))??;
    if !portal.is_open() {
        connection.close(H3_NO_ERROR.into(), b"");
        driver.abort();
        return Err(Error::new(Failure::InvalidState, "the Portal is retired"));
    }
    Ok(CatcherTunnel {
        window: contact.window,
        pins,
        ready: Instant::now(),
        connection,
        sender,
        driver,
        endpoint,
    })
}

#[cfg(test)]
mod tests {
    use portal_core::manifest::Manifest;

    use super::*;
    use crate::{GROUP_SECRET_BYTES, PortalKey};

    /// Secure entropy that is never available.
    struct Unavailable;

    impl Entropy for Unavailable {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), Failure> {
            Err(Failure::InvalidState)
        }
    }

    #[tokio::test]
    async fn a_read_loop_that_draws_no_index_counts_and_fails_without_reading() {
        let manifest = Manifest::from_files(
            include_bytes!("../../communities/loopback.community"),
            include_bytes!("../../communities/loopback.hash"),
        )
        .unwrap();
        let mut secret = [7; GROUP_SECRET_BYTES];
        let key = PortalKey::from_secret(manifest, "test".to_owned(), &mut secret).unwrap();
        let portal = Portal::from_key(key).unwrap();
        let cell = Arc::new(Cell::new(CatcherState::default(), None));
        let mut state = cell.observe();
        let journal = Arc::new(Scrivener::bounded(1));
        tokio::spawn(read_loop(
            portal.clone(),
            DropspotReader::new(portal.key.manifest()),
            journal.clone(),
            Guard::new(cell, CatcherStatus::Stopped),
            Unavailable,
        ));

        assert_eq!(state.wait_for_failure().await, Ok(Failure::InvalidState));
        portal.retire();
        let catch = state.settled().await.catch;
        assert!(catch.failed_reads >= 1, "{catch:?}");
        assert_eq!(catch.reads, 0, "{catch:?}");
        assert!(journal.read_all().is_empty());
    }
}
