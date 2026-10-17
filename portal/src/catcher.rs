//! The catcher: Step 7's polling, Step 8's opening, Step 9's observing, Step 10's knocks, and
//! Step 11's dial. It reads Dropspots and never writes to them.

use std::{collections::VecDeque, net::SocketAddr, sync::Arc, time::Duration};

use bytes::Bytes;
use portal_core::{
    entropy,
    failure::Failure,
    knock::{KNOCK_BYTES, KnockKey, Pin},
    observe::{Discovery, Observer},
    pitch,
};
use quinn::{EndpointConfig, TokioRuntime};
use tokio::{net::UdpSocket, task::JoinSet, time::Instant};

use crate::{
    Error, OsEntropy, Portal,
    dropspot::DropspotReader,
    platform::later,
    scrivener::{Scrivener, Tail},
    state::{Cell, Component, Contract, Guard, Observed, Sink, Status, WeakGuard, counts},
    transport::{TunnelKey, unspecified},
    tunnel::{CatcherTunnel, H3_NO_ERROR, h3_client},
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
    /// Reads that failed or passed their deadline.
    pub failed_reads: u64,
    /// Journal entries whose every slot was tried.
    pub examined: u64,
    /// Journal entries the full journal dropped before they were examined.
    pub skipped: u64,
    /// Pitches opened, published with the entry they came from before any is observed.
    pub opened: u64,
    /// Windows observed, published before they are handed off.
    pub discoveries: u64,
    /// Discoveries of this Portal's own publications, which it never knocks.
    pub own: u64,
    /// Discoveries that waited too long to be knocked to still be live.
    pub stale: u64,
    /// Knocks sent.
    pub knocks: u64,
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
    answered,
    failed_dials
});

/// What a catcher is doing. It polls, opens, and observes in the background throughout; one
/// `catch` at a time knocks what it observes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CatcherStatus {
    /// No `catch` is running.
    #[default]
    Polling,
    /// A `catch` is knocking each discovery as it is handed off.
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

/// A catcher's state. It settles once the catcher is dropped or its Portal retires, and every
/// task it ran has ended.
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

/// A contact: the discovery's window, the address that replied, the socket that knocked, the
/// catcher's tunnel key, and the pitcher's pin.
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
    /// The longest a window can stay live after it is observed:
    /// `(window_rounds - 1) x round_period_ms + knock_lifetime_ms`.
    stale_after_ms: i64,
    budget: Duration,
    idle: Duration,
    _work: JoinSet<()>,
}

impl Catcher {
    /// `Portal::catcher`, with every counter delta also applied to `sink`.
    pub(crate) fn new(portal: &Arc<Portal>, sink: Option<Sink<CatchTelemetry>>) -> Self {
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
                ),
            ));
        }
        work.spawn(until_retired(
            portal.clone(),
            open_and_observe(portal.clone(), journal, discovered, guard.clone()),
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

    /// Knocks each discovery as it is handed off until one knock is answered and its handshake
    /// yields a ready tunnel. Polling goes on in the background either way. The Portal's own
    /// publications are never knocked: a Portal is one role in a rendezvous. Fails at once once
    /// the Portal is retired.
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
                    match dial(&self.portal, contact, self.budget, self.idle).await {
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
                        knocks.spawn(knock(discovered.clone(), self.budget, guard.clone()));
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

/// `read_loop`: reads a Dropspot chosen uniformly at random, then another, as often as it can,
/// appending each read with the index it chose.
async fn read_loop(
    portal: Arc<Portal>,
    reader: DropspotReader,
    journal: Arc<Scrivener<(u16, Bytes)>>,
    guard: Guard<CatcherState>,
) {
    while portal.is_open() {
        let Ok(index) = entropy::below(&mut OsEntropy, portal.parameters.dropspot_count) else {
            tokio::time::sleep(FAILED_READ_PAUSE).await;
            continue;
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

/// `open_journal` and `observe` in one: tries every slot of every entry under the index it was
/// read from, appends each pitch that opens to the opened journal, counts it with the opened
/// journal as it then stands, and hands off each window that meets the quorum.
async fn open_and_observe(
    portal: Arc<Portal>,
    journal: Arc<Scrivener<(u16, Bytes)>>,
    discovered: Arc<Scrivener<Discovered>>,
    guard: Guard<CatcherState>,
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
        let opener = portal.clone();
        let pitches = tokio::task::spawn_blocking(move || {
            let (y, blob) = &*entry;
            let parameters = opener.parameters;
            blob.chunks(parameters.slot_size_bytes)
                .filter_map(|slot| pitch::open(opener.key.group_key(), *y, slot, &parameters).ok())
                .collect::<Vec<_>>()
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
                // A Portal is one role in a rendezvous: its own windows are never knocked, and
                // their keys are not kept.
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

/// `knock`: one datagram from a fresh socket to each of the discovery's addresses, all launched
/// at once; the first valid reply makes a contact.
async fn knock(
    discovered: Arc<Discovered>,
    budget: Duration,
    guard: Guard<CatcherState>,
) -> Option<Contact> {
    let (_, discovery) = &*discovered;
    let knock_key = KnockKey::new(&discovery.key);
    let mut replies = JoinSet::new();
    for address in discovery.addresses.iter().copied() {
        let (knock_key, guard, window) = (knock_key.clone(), guard.clone(), discovery.w);
        replies.spawn(async move {
            let tunnel_key = TunnelKey::generate().ok()?;
            let socket = UdpSocket::bind(unspecified(address)).await.ok()?;
            socket
                .send_to(&knock_key.knock(tunnel_key.pin()), address)
                .await
                .ok()?;
            guard.update(|state| state.catch.knocks += 1);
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

/// `dial`: QUIC from the socket that knocked to the address that replied, authenticated by the
/// catcher's tunnel key and accepting only the pitcher's pinned key.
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
    let address = contact.address;
    let handshake = async {
        let connection = endpoint
            .connect_with(config, address, &address.ip().to_string())
            .map_err(|error| invalid(&error))?
            .await
            .map_err(|error| Error::new(check.failure(), error.to_string()))?;
        let (sender, driver) = h3_client(&connection).await.map_err(Error::tunnel)?;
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
        connection,
        sender,
        driver,
        endpoint,
    })
}
