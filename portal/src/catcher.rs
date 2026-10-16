//! The catcher: Step 7's polling, Step 8's opening, Step 9's observing, Step 10's knocks, and
//! Step 11's dial. It reads Dropspots and never writes to them.

use std::{
    future::Future,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use portal_core::{
    entropy,
    failure::Failure,
    knock::{KNOCK_BYTES, KnockKey, Pin},
    observe::{Discovery, Observer},
    pitch::{self, Pitch},
};
use quinn::{EndpointConfig, TokioRuntime};
use tokio::{net::UdpSocket, task::JoinSet, time::Instant};

use crate::{
    Error, OsEntropy, Portal,
    dropspot::DropspotReader,
    journal::{self, Journal},
    platform::later,
    state::{Cell, Component, Guard, Observed, Settles, Sink, WeakGuard, counts},
    transport::TunnelKey,
    tunnel::{CatcherTunnel, H3_NO_ERROR},
};

/// A pause after a failed read, so an unreachable Dropspot does not spin a read loop.
const FAILED_READ_PAUSE: Duration = Duration::from_millis(50);

/// The most handed-off windows waiting to be knocked; a newer one drops the oldest.
const DISCOVERY_QUEUE: usize = 64;

/// What the catcher has read, opened, and knocked, recorded only locally.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CatchTelemetry {
    /// Reads appended to the journal, published before an opener can reach them.
    pub reads: u64,
    /// Reads that failed or passed their deadline.
    pub failed_reads: u64,
    /// Journal entries whose every slot was tried.
    pub examined: u64,
    /// Pitches opened, published with the entry they came from once they are appended.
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
    opened,
    discoveries,
    own,
    stale,
    knocks,
    answered,
    failed_dials
});

/// A catcher's state. It settles once the catcher is dropped or its Portal retires, and every
/// task it ran has ended.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CatcherState {
    pub catch: CatchTelemetry,
    pub stopped: bool,
}

impl Settles for CatcherState {
    fn is_settled(&self) -> bool {
        self.stopped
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
    discoveries: tokio::sync::Mutex<journal::Reader<Discovered>>,
    /// The longest a window can stay live after it is observed:
    /// `(window_rounds - 1) x round_period_ms + knock_lifetime_ms`.
    stale_after_ms: i64,
    budget: Duration,
    idle: Duration,
    _work: JoinSet<()>,
}

impl Catcher {
    /// Starts `dropspots_read_per_poll` read loops, the opener, and the observer.
    pub fn new(portal: &Arc<Portal>) -> Self {
        Self::with_sink(portal, None)
    }

    /// `new`, with every counter delta also applied to `sink`.
    pub(crate) fn with_sink(portal: &Arc<Portal>, sink: Option<Sink<CatchTelemetry>>) -> Self {
        let parameters = portal.parameters;
        let settings = portal.key.manifest().settings();
        let cell = Arc::new(Cell::new(CatcherState::default(), sink));
        let state = cell.observe();
        let guard = Guard::new(cell, |state| state.stopped = true);
        let journal = Arc::new(Journal::new(settings.community.journal_entries as usize));
        let opened = Arc::new(Journal::new(
            settings.community.opened_journal_entries as usize,
        ));
        let discovered = Arc::new(Journal::new(DISCOVERY_QUEUE));
        let discoveries = discovered.reader();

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
            open_journal(portal.clone(), journal, opened.clone(), guard.clone()),
        ));
        work.spawn(until_retired(
            portal.clone(),
            observe(portal.clone(), opened, discovered, guard.clone()),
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
        let mut knocks = JoinSet::new();
        loop {
            tokio::select! {
                // Retirement first: a buffered discovery is never knocked after it.
                biased;
                () = self.portal.retired() => return Err(retired()),
                Some(knocked) = knocks.join_next(), if !knocks.is_empty() => {
                    let Ok(Some(contact)) = knocked else { continue };
                    guard.update(|state| state.catch.answered += 1);
                    // One knock is answered: stop knocking while its handshake runs.
                    knocks.abort_all();
                    match dial(&self.portal, contact, self.budget, self.idle).await {
                        Ok(tunnel) => return Ok(tunnel),
                        Err(_) => guard.update(|state| state.catch.failed_dials += 1),
                    }
                }
                discovered = discoveries.next() => {
                    let (observed_ms, discovery) = &*discovered;
                    let waited = self.portal.clock.now_ms().saturating_sub(*observed_ms);
                    // Published since it was observed.
                    if self.portal.published(&discovery.publication_id) {
                        guard.update(|state| state.catch.own += 1);
                    } else if waited > self.stale_after_ms {
                        guard.update(|state| state.catch.stale += 1);
                    } else {
                        knocks.spawn(knock(discovered.clone(), self.budget, guard.clone()));
                    }
                }
            }
        }
    }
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
    journal: Arc<Journal<(u16, Bytes)>>,
    guard: Guard<CatcherState>,
) {
    while portal.is_open() {
        let Ok(index) = entropy::below(&mut OsEntropy, portal.parameters.dropspot_count) else {
            tokio::time::sleep(FAILED_READ_PAUSE).await;
            continue;
        };
        let y = u16::try_from(index).expect("Dropspot indices fit in U16");
        match reader.read(y).await {
            Ok(blob) => journal.append_then((y, blob), || {
                guard.update(|state| state.catch.reads += 1);
            }),
            Err(_) => {
                guard.update(|state| state.catch.failed_reads += 1);
                tokio::time::sleep(FAILED_READ_PAUSE).await;
            }
        }
    }
}

/// `open_journal`: tries every slot of every entry under the index it was read from.
async fn open_journal(
    portal: Arc<Portal>,
    journal: Arc<Journal<(u16, Bytes)>>,
    opened: Arc<Journal<Pitch>>,
    guard: Guard<CatcherState>,
) {
    let mut entries = journal.reader();
    loop {
        let entry = entries.next().await;
        let portal = portal.clone();
        let pitches = tokio::task::spawn_blocking(move || {
            let (y, blob) = &*entry;
            let parameters = portal.parameters;
            blob.chunks(parameters.slot_size_bytes)
                .filter_map(|slot| pitch::open(portal.key.group_key(), *y, slot, &parameters).ok())
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let count = pitches.len() as u64;
        for pitch in pitches {
            opened.append(pitch);
        }
        guard.update(|state| {
            state.catch.examined += 1;
            state.catch.opened += count;
        });
    }
}

/// `observe`: counts each opened pitch with the opened journal and hands off each window that
/// meets the quorum.
async fn observe(
    portal: Arc<Portal>,
    opened: Arc<Journal<Pitch>>,
    discovered: Arc<Journal<Discovered>>,
    guard: Guard<CatcherState>,
) {
    let mut observer = Observer::new(portal.parameters);
    let mut entries = opened.reader();
    loop {
        let entry = entries.next().await;
        let snapshot = opened.snapshot();
        let discoveries = observer.observe(&entry, snapshot.iter().map(|pitch| &**pitch));
        for discovery in discoveries {
            // A Portal is one role in a rendezvous: its own windows are never knocked, and their
            // keys are not kept.
            let own = portal.published(&discovery.publication_id);
            guard.update(|state| {
                state.catch.discoveries += 1;
                if own {
                    state.catch.own += 1;
                }
            });
            if !own {
                discovered.append((portal.clock.now_ms(), discovery));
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
            let local = match address {
                SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
                SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
            };
            let socket = UdpSocket::bind(local).await.ok()?;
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
            .map_err(|error| {
                let failure = if check.mismatched() {
                    Failure::PeerNotAuthorized
                } else {
                    Failure::InvalidState
                };
                Error::new(failure, error.to_string())
            })?;
        let (mut driver, sender) = h3::client::builder()
            .send_grease(false)
            .build::<_, _, Bytes>(h3_quinn::Connection::new(connection.clone()))
            .await
            .map_err(Error::tunnel)?;
        let driver = tokio::spawn(async move {
            let _ = std::future::poll_fn(|context| driver.poll_close(context)).await;
        });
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
        _endpoint: endpoint,
    })
}
