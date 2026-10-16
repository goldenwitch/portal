//! The catcher: Step 7's polling, Step 8's opening, Step 9's observing, Step 10's knocks, and
//! Step 11's dial. It reads Dropspots and never writes to them.

use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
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
    transport::TunnelKey,
    tunnel::{CatcherTunnel, H3_NO_ERROR},
};

/// A pause after a failed read, so an unreachable Dropspot does not spin a read loop.
const FAILED_READ_PAUSE: Duration = Duration::from_millis(50);

/// The most handed-off windows waiting to be knocked; a newer one drops the oldest.
const DISCOVERY_QUEUE: usize = 64;

#[derive(Default)]
struct CatchCounters {
    reads: AtomicU64,
    failed_reads: AtomicU64,
    opened: AtomicU64,
    discoveries: AtomicU64,
    own: AtomicU64,
    stale: AtomicU64,
    knocks: AtomicU64,
    answered: AtomicU64,
    failed_dials: AtomicU64,
}

/// What the catcher has read, opened, and knocked, recorded only locally.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CatchTelemetry {
    /// Reads appended to the journal.
    pub reads: u64,
    /// Reads that failed or passed their deadline.
    pub failed_reads: u64,
    /// Pitches opened.
    pub opened: u64,
    /// Windows observed and handed off.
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

impl CatchTelemetry {
    /// Counts `other`'s reads, discoveries, and knocks as well.
    pub(crate) fn add(&mut self, other: Self) {
        self.reads += other.reads;
        self.failed_reads += other.failed_reads;
        self.opened += other.opened;
        self.discoveries += other.discoveries;
        self.own += other.own;
        self.stale += other.stale;
        self.knocks += other.knocks;
        self.answered += other.answered;
        self.failed_dials += other.failed_dials;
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

/// A handed-off window and when it was handed off.
type Discovered = (Instant, Discovery);

/// The catcher of a Portal. From creation until it is dropped or the Portal retires, it polls,
/// opens, and observes in the background, whatever it has found; `catch` knocks what it
/// observes.
pub struct Catcher {
    portal: Arc<Portal>,
    counters: Arc<CatchCounters>,
    discoveries: tokio::sync::Mutex<journal::Reader<Discovered>>,
    /// The longest a window can stay live after it is observed:
    /// `(window_rounds - 1) x round_period_ms + knock_lifetime_ms`.
    stale_after: Duration,
    budget: Duration,
    idle: Duration,
    _work: JoinSet<()>,
}

impl Catcher {
    /// Starts `dropspots_read_per_poll` read loops, the opener, and the observer.
    pub fn new(portal: &Arc<Portal>) -> Self {
        let parameters = portal.parameters;
        let settings = portal.key.manifest().settings();
        let counters = Arc::new(CatchCounters::default());
        let journal = Arc::new(Journal::new(settings.community.journal_entries as usize));
        let opened = Arc::new(Journal::new(
            settings.community.opened_journal_entries as usize,
        ));
        let discovered = Arc::new(Journal::new(DISCOVERY_QUEUE));
        let discoveries = discovered.reader();

        let mut work = JoinSet::new();
        let reader = DropspotReader::new(portal.key.manifest());
        for _ in 0..parameters.dropspots_read_per_poll {
            work.spawn(read_loop(
                portal.clone(),
                reader.clone(),
                journal.clone(),
                counters.clone(),
            ));
        }
        work.spawn(open_journal(
            portal.clone(),
            journal,
            opened.clone(),
            counters.clone(),
        ));
        work.spawn(observe(
            portal.clone(),
            opened,
            discovered,
            counters.clone(),
        ));
        let stale_after = (parameters.window_rounds - 1)
            .saturating_mul(parameters.round_period_ms)
            .saturating_add(parameters.knock_lifetime_ms);
        Self {
            portal: portal.clone(),
            counters,
            discoveries: tokio::sync::Mutex::new(discoveries),
            stale_after: Duration::from_millis(stale_after),
            budget: Duration::from_secs(settings.lifecycle.handshake_budget_seconds),
            idle: Duration::from_secs(settings.lifecycle.idle_timeout_seconds),
            _work: work,
        }
    }

    pub fn telemetry(&self) -> CatchTelemetry {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let counters = &self.counters;
        CatchTelemetry {
            reads: load(&counters.reads),
            failed_reads: load(&counters.failed_reads),
            opened: load(&counters.opened),
            discoveries: load(&counters.discoveries),
            own: load(&counters.own),
            stale: load(&counters.stale),
            knocks: load(&counters.knocks),
            answered: load(&counters.answered),
            failed_dials: load(&counters.failed_dials),
        }
    }

    /// Knocks each discovery as it is handed off until one knock is answered and its handshake
    /// yields a ready tunnel. Polling goes on in the background either way. The Portal's own
    /// publications are never knocked: a Portal is one role in a rendezvous.
    pub async fn catch(&self) -> Result<CatcherTunnel, Error> {
        let retired = || Error::new(Failure::InvalidState, "the Portal is retired");
        let mut discoveries = self.discoveries.lock().await;
        let mut knocks = JoinSet::new();
        loop {
            tokio::select! {
                discovered = discoveries.next() => {
                    let (observed, discovery) = &*discovered;
                    // Published since it was observed.
                    if self.portal.published(&discovery.publication_id) {
                        self.counters.own.fetch_add(1, Ordering::Relaxed);
                    } else if observed.elapsed() > self.stale_after {
                        self.counters.stale.fetch_add(1, Ordering::Relaxed);
                    } else {
                        knocks.spawn(knock(discovered.clone(), self.budget, self.counters.clone()));
                    }
                }
                Some(knocked) = knocks.join_next(), if !knocks.is_empty() => {
                    let Ok(Some(contact)) = knocked else { continue };
                    self.counters.answered.fetch_add(1, Ordering::Relaxed);
                    // One knock is answered: stop knocking while its handshake runs.
                    knocks.abort_all();
                    match dial(&self.portal, contact, self.budget, self.idle).await {
                        Ok(tunnel) => return Ok(tunnel),
                        Err(_) => {
                            self.counters.failed_dials.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                () = self.portal.retired() => return Err(retired()),
            }
        }
    }
}

/// `read_loop`: reads a Dropspot chosen uniformly at random, then another, as often as it can,
/// appending each read with the index it chose.
async fn read_loop(
    portal: Arc<Portal>,
    reader: DropspotReader,
    journal: Arc<Journal<(u16, Bytes)>>,
    counters: Arc<CatchCounters>,
) {
    while portal.is_open() {
        let Ok(index) = entropy::below(&mut OsEntropy, portal.parameters.dropspot_count) else {
            tokio::time::sleep(FAILED_READ_PAUSE).await;
            continue;
        };
        let y = u16::try_from(index).expect("Dropspot indices fit in U16");
        match reader.read(y).await {
            Ok(blob) => {
                counters.reads.fetch_add(1, Ordering::Relaxed);
                journal.append((y, blob));
            }
            Err(_) => {
                counters.failed_reads.fetch_add(1, Ordering::Relaxed);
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
    counters: Arc<CatchCounters>,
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
        for pitch in pitches {
            counters.opened.fetch_add(1, Ordering::Relaxed);
            opened.append(pitch);
        }
    }
}

/// `observe`: counts each opened pitch with the opened journal and hands off each window that
/// meets the quorum.
async fn observe(
    portal: Arc<Portal>,
    opened: Arc<Journal<Pitch>>,
    discovered: Arc<Journal<Discovered>>,
    counters: Arc<CatchCounters>,
) {
    let mut observer = Observer::new(portal.parameters);
    let mut entries = opened.reader();
    loop {
        let entry = entries.next().await;
        let snapshot = opened.snapshot();
        let discoveries = observer.observe(&entry, snapshot.iter().map(|pitch| &**pitch));
        for discovery in discoveries {
            counters.discoveries.fetch_add(1, Ordering::Relaxed);
            // A Portal is one role in a rendezvous: its own windows are never knocked, and their
            // keys are not kept.
            if portal.published(&discovery.publication_id) {
                counters.own.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            discovered.append((Instant::now(), discovery));
        }
    }
}

/// `knock`: one datagram from a fresh socket to each of the discovery's addresses, all launched
/// at once; the first valid reply makes a contact.
async fn knock(
    discovered: Arc<Discovered>,
    budget: Duration,
    counters: Arc<CatchCounters>,
) -> Option<Contact> {
    let (_, discovery) = &*discovered;
    let knock_key = KnockKey::new(&discovery.key);
    let mut replies = JoinSet::new();
    for address in discovery.addresses.iter().copied() {
        let (knock_key, counters, window) = (knock_key.clone(), counters.clone(), discovery.w);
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
            counters.knocks.fetch_add(1, Ordering::Relaxed);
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
