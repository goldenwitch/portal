//! The pitcher: Step 4's publication, Step 6's writes, Step 10's answers, and Step 11's
//! accepted handshakes. It writes to Dropspots and never reads them.

use std::{
    collections::HashMap,
    fmt,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use http::StatusCode;
use portal_core::{
    failure::Failure,
    knock::{KNOCK_BYTES, Pin},
    publication::{Answer, Publication as Rounds},
};
use quinn::{EndpointConfig, Runtime, TokioRuntime};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};

use crate::{
    Error, OsEntropy, Portal,
    dropspot::DropspotWriter,
    gate::{Admitted, Datagram, Gate},
    platform::later,
    transport::TunnelKey,
    tunnel::{H3_NO_ERROR, PitcherTunnel},
};

/// How many unread datagrams an address queues before it drops more.
const KNOCK_QUEUE: usize = 1024;

/// How long a source stays admitted after its handshake fails or its tunnel closes, so QUIC's
/// closing packets still reach it: the gate sends nothing to a source it no longer admits.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// An active publication's rounds and windows, shared with the knocks that may name them.
pub(crate) struct PublicationState {
    pub(crate) id: [u8; 32],
    /// `None` once retired: the windows and their keys are forgotten.
    rounds: Mutex<Option<Rounds>>,
    expires: Instant,
    writes: WriteCounters,
}

impl PublicationState {
    pub(crate) fn retire(&self) {
        self.rounds.lock().expect("publication lock").take();
    }

    fn is_active(&self) -> bool {
        Instant::now() < self.expires && self.rounds.lock().expect("publication lock").is_some()
    }
}

#[derive(Default)]
struct WriteCounters {
    rounds: AtomicU64,
    unwritten_rounds: AtomicU64,
    launched: AtomicU64,
    stored: AtomicU64,
    refused: AtomicU64,
    failed: AtomicU64,
}

/// The outcomes of a publication's writes, which are telemetry only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WriteTelemetry {
    /// Rounds emitted.
    pub rounds: u64,
    /// Rounds that failed and wrote nothing.
    pub unwritten_rounds: u64,
    /// Writes launched.
    pub launched: u64,
    /// Writes a Dropspot stored with `204 No Content`.
    pub stored: u64,
    /// Writes a Dropspot answered with another status.
    pub refused: u64,
    /// Writes that ended in an error or passed their deadline.
    pub failed: u64,
}

impl WriteTelemetry {
    /// Counts `other`'s writes as well.
    pub(crate) fn add(&mut self, other: Self) {
        self.rounds += other.rounds;
        self.unwritten_rounds += other.unwritten_rounds;
        self.launched += other.launched;
        self.stored += other.stored;
        self.refused += other.refused;
        self.failed += other.failed;
    }
}

/// A publication the pitcher keeps active; dropping it retires it.
pub struct Publication {
    portal: Arc<Portal>,
    state: Arc<PublicationState>,
    task: JoinHandle<()>,
}

impl Publication {
    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }

    /// When the publication expires.
    pub(crate) fn expires(&self) -> Instant {
        self.state.expires
    }

    pub fn telemetry(&self) -> WriteTelemetry {
        let writes = &self.state.writes;
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        WriteTelemetry {
            rounds: load(&writes.rounds),
            unwritten_rounds: load(&writes.unwritten_rounds),
            launched: load(&writes.launched),
            stored: load(&writes.stored),
            refused: load(&writes.refused),
            failed: load(&writes.failed),
        }
    }

    /// Ends the publication: no more rounds, and its windows answer no knocks.
    pub fn retire(&self) {
        unregister(&self.portal, &self.state);
        self.task.abort();
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        self.retire();
    }
}

impl fmt::Debug for Publication {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Publication")
            .field("active", &self.is_active())
            .field("telemetry", &self.telemetry())
            .finish()
    }
}

fn unregister(portal: &Portal, state: &Arc<PublicationState>) {
    portal
        .publications
        .lock()
        .expect("publication lock")
        .retain(|publication| !Arc::ptr_eq(publication, state));
    state.retire();
}

#[derive(Default)]
struct PitchCounters {
    datagrams: AtomicU64,
    rejected: AtomicU64,
    answered: AtomicU64,
    failed_handshakes: AtomicU64,
    tunnels: AtomicU64,
}

/// What the pitcher's addresses have read and answered, recorded only locally.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PitchTelemetry {
    /// Datagrams read from sources no knock admitted.
    pub datagrams: u64,
    /// Datagrams that were not a knock for a live window that had answered none.
    pub rejected: u64,
    /// Knocks answered.
    pub answered: u64,
    /// Admitted handshakes that failed or passed their deadline.
    pub failed_handshakes: u64,
    /// Ready tunnels.
    pub tunnels: u64,
}

/// One admission: the source a knock came from, the window it was keyed by, the pitcher's
/// tunnel key, and the catcher's pin.
struct Admission {
    id: u64,
    publication: Arc<PublicationState>,
    window: u64,
    tunnel_key: TunnelKey,
    pin_c: Pin,
    replied: Instant,
}

/// One address where the pitcher accepts knocks.
struct Address {
    gate: Arc<Gate>,
    admitted: Arc<Admitted>,
    pending: Mutex<HashMap<SocketAddr, Admission>>,
}

impl Address {
    /// Drops admission `id` unless its handshake began, and with it the source's admission.
    fn expire(&self, source: SocketAddr, id: u64) {
        let mut pending = self.pending.lock().expect("admission lock");
        if pending
            .get(&source)
            .is_some_and(|admission| admission.id == id)
        {
            pending.remove(&source);
            self.admitted.remove(&source);
        }
    }
}

/// The pitcher of a Portal: its addresses, which read knocks and accept the handshakes they
/// admit, and the publications that advertise them.
pub struct Pitcher {
    portal: Arc<Portal>,
    local: Vec<SocketAddr>,
    endpoints: Vec<quinn::Endpoint>,
    tunnels: tokio::sync::Mutex<mpsc::UnboundedReceiver<PitcherTunnel>>,
    counters: Arc<PitchCounters>,
    tasks: Vec<JoinHandle<()>>,
}

impl Pitcher {
    /// Binds a UDP socket at each of `addresses`, where the pitcher reads knocks.
    pub fn bind(portal: &Arc<Portal>, addresses: &[SocketAddr]) -> Result<Self, Error> {
        let lifecycle = portal.key.manifest().settings().lifecycle;
        let budget = Duration::from_secs(lifecycle.handshake_budget_seconds);
        let idle = Duration::from_secs(lifecycle.idle_timeout_seconds);
        let runtime: Arc<dyn Runtime> = Arc::new(TokioRuntime);
        let counters = Arc::new(PitchCounters::default());
        let (tunnel_sender, tunnels) = mpsc::unbounded_channel();
        let next_admission = Arc::new(AtomicU64::new(0));
        let mut pitcher = Self {
            portal: portal.clone(),
            local: Vec::new(),
            endpoints: Vec::new(),
            tunnels: tokio::sync::Mutex::new(tunnels),
            counters: counters.clone(),
            tasks: Vec::new(),
        };
        for address in addresses {
            let bind_error = |error: std::io::Error| {
                Error::new(Failure::InvalidState, format!("bind {address}: {error}"))
            };
            let socket = std::net::UdpSocket::bind(address).map_err(bind_error)?;
            let local = socket.local_addr().map_err(bind_error)?;
            let (knock_sender, knocks) = mpsc::channel(KNOCK_QUEUE);
            let admitted = Arc::new(Admitted::default());
            let gate = Arc::new(Gate::new(
                runtime.wrap_udp_socket(socket).map_err(bind_error)?,
                admitted.clone(),
                knock_sender,
            ));
            // QUIC needs a server configuration to see a handshake at all; each admitted
            // handshake replaces it with one for its own keys, so this one never completes.
            let unreachable = TunnelKey::generate()
                .map_err(|error| Error::new(Failure::InvalidState, error.to_string()))?
                .accept_config([0; 32], idle)
                .0;
            let endpoint = quinn::Endpoint::new_with_abstract_socket(
                EndpointConfig::default(),
                Some(unreachable),
                gate.clone(),
                runtime.clone(),
            )
            .map_err(bind_error)?;
            let address = Arc::new(Address {
                gate,
                admitted,
                pending: Mutex::new(HashMap::new()),
            });
            pitcher.tasks.push(tokio::spawn(answer_knocks(
                portal.clone(),
                address.clone(),
                knocks,
                counters.clone(),
                next_admission.clone(),
                budget,
            )));
            pitcher.tasks.push(tokio::spawn(accept_handshakes(
                portal.clone(),
                endpoint.clone(),
                address,
                tunnel_sender.clone(),
                counters.clone(),
                budget,
                idle,
            )));
            pitcher.local.push(local);
            pitcher.endpoints.push(endpoint);
        }
        Ok(pitcher)
    }

    /// The addresses the pitcher's sockets are bound to.
    pub fn local_addresses(&self) -> &[SocketAddr] {
        &self.local
    }

    /// Resolves once every connection at the pitcher's addresses has closed and its peer has
    /// been told.
    pub(crate) async fn wait_idle(&self) {
        for endpoint in &self.endpoints {
            endpoint.wait_idle().await;
        }
    }

    /// `publish`: starts a publication whose windows seal `addresses`, the literal addresses
    /// where this pitcher receives inbound UDP, in order of preference.
    pub fn publish(&self, addresses: Vec<SocketAddr>) -> Result<Publication, Error> {
        let portal = &self.portal;
        let lifecycle = portal.key.manifest().settings().lifecycle;
        let state = {
            let mut publications = portal.publications.lock().expect("publication lock");
            if !portal.is_open() {
                return Err(Error::new(
                    Failure::PublicationInactive,
                    "the Portal is retired",
                ));
            }
            if publications.len() as u64 >= lifecycle.max_active_publications {
                return Err(Error::new(
                    Failure::CapacityExceeded,
                    "max_active_publications publications are active",
                ));
            }
            let rounds = Rounds::new(portal.parameters, addresses, &mut OsEntropy)
                .map_err(|failure| Error::new(failure, "publish"))?;
            portal.record_publication(*rounds.id());
            let lifetime = Duration::from_secs(lifecycle.publication_lifetime_seconds);
            let state = Arc::new(PublicationState {
                id: *rounds.id(),
                rounds: Mutex::new(Some(rounds)),
                expires: later(Instant::now(), lifetime),
                writes: WriteCounters::default(),
            });
            publications.push(state.clone());
            state
        };
        let task = tokio::spawn(emit_rounds(
            portal.clone(),
            state.clone(),
            DropspotWriter::new(portal.key.manifest()),
        ));
        Ok(Publication {
            portal: portal.clone(),
            state,
            task,
        })
    }

    /// The next ready tunnel, or `None` once the pitcher has stopped.
    pub async fn accept(&self) -> Option<PitcherTunnel> {
        self.tunnels.lock().await.recv().await
    }

    pub fn telemetry(&self) -> PitchTelemetry {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        PitchTelemetry {
            datagrams: load(&self.counters.datagrams),
            rejected: load(&self.counters.rejected),
            answered: load(&self.counters.answered),
            failed_handshakes: load(&self.counters.failed_handshakes),
            tunnels: load(&self.counters.tunnels),
        }
    }
}

impl Drop for Pitcher {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        for endpoint in &self.endpoints {
            endpoint.close(H3_NO_ERROR.into(), b"");
        }
    }
}

/// Emits one round every `round_period_ms` while the publication is active, writing each
/// pitch to the Dropspot it was sealed for, all at once and waiting on none. Between rounds it
/// forgets each window's key as the window stops being live, and the publication's at expiry.
async fn emit_rounds(portal: Arc<Portal>, state: Arc<PublicationState>, writer: DropspotWriter) {
    let mut ticks = tokio::time::interval(Duration::from_millis(portal.parameters.round_period_ms));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_witnessed = i64::MIN;
    loop {
        let window_ends = state
            .rounds
            .lock()
            .expect("publication lock")
            .as_ref()
            .and_then(Rounds::next_window_end_ms);
        let forget_at = window_ends.map(|ends| portal.clock.instant_of(ends));
        tokio::select! {
            // Expiry first: a tick that falls on it emits nothing.
            biased;
            _ = tokio::time::sleep_until(state.expires) => {
                unregister(&portal, &state);
                return;
            }
            _ = ticks.tick() => {}
            _ = sleep_until_some(forget_at) => {
                if let Some(rounds) = state.rounds.lock().expect("publication lock").as_mut() {
                    rounds.forget(portal.clock.now_ms());
                }
                continue;
            }
        }
        let witnessed = portal.clock.now_ms().max(last_witnessed.saturating_add(1));
        last_witnessed = witnessed;
        let round = {
            let mut rounds = state.rounds.lock().expect("publication lock");
            let Some(rounds) = rounds.as_mut() else {
                return;
            };
            rounds.forget(witnessed);
            rounds.emit(portal.key.group_key(), witnessed, &mut OsEntropy)
        };
        let writes = &state.writes;
        match round {
            Ok(round) => {
                writes.rounds.fetch_add(1, Ordering::Relaxed);
                for (y, pitch) in round.pitches {
                    writes.launched.fetch_add(1, Ordering::Relaxed);
                    let (writer, state) = (writer.clone(), state.clone());
                    tokio::spawn(async move {
                        let counter = match writer.write(y, Bytes::from(pitch)).await {
                            Ok(StatusCode::NO_CONTENT) => &state.writes.stored,
                            Ok(_) => &state.writes.refused,
                            Err(_) => &state.writes.failed,
                        };
                        counter.fetch_add(1, Ordering::Relaxed);
                    });
                }
            }
            Err(Failure::PublicationInactive) => {
                unregister(&portal, &state);
                return;
            }
            Err(_) => {
                writes.unwritten_rounds.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

async fn sleep_until_some(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// `answer` over every live window of every active publication.
fn answer(portal: &Portal, datagram: &[u8]) -> Result<(Arc<PublicationState>, Answer), Failure> {
    if datagram.len() != KNOCK_BYTES {
        return Err(Failure::InvalidMessage);
    }
    let now = portal.clock.now_ms();
    let publications = portal
        .publications
        .lock()
        .expect("publication lock")
        .clone();
    for publication in publications {
        if Instant::now() >= publication.expires {
            continue;
        }
        let answered = {
            let mut rounds = publication.rounds.lock().expect("publication lock");
            let Some(rounds) = rounds.as_mut() else {
                continue;
            };
            rounds.forget(now);
            rounds.answer(datagram, now)
        };
        if let Some(answered) = answered {
            return answered.map(|answer| (publication, answer));
        }
    }
    Err(Failure::KnockRejected)
}

/// Reads every datagram from a source no knock admitted, and replies only to a valid knock.
async fn answer_knocks(
    portal: Arc<Portal>,
    address: Arc<Address>,
    mut knocks: mpsc::Receiver<Datagram>,
    counters: Arc<PitchCounters>,
    next_admission: Arc<AtomicU64>,
    budget: Duration,
) {
    while let Some(Datagram {
        bytes,
        source,
        destination,
    }) = knocks.recv().await
    {
        counters.datagrams.fetch_add(1, Ordering::Relaxed);
        // A failed check or KnockRejected is recorded only here; nothing is sent.
        let Ok((publication, answered)) = answer(&portal, &bytes) else {
            counters.rejected.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let Ok(tunnel_key) = TunnelKey::generate() else {
            counters.rejected.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let reply = answered.knock_key.reply(&answered.pin_c, tunnel_key.pin());
        let id = next_admission.fetch_add(1, Ordering::Relaxed);
        let replied = Instant::now();
        address.pending.lock().expect("admission lock").insert(
            source,
            Admission {
                id,
                publication,
                window: answered.w,
                tunnel_key,
                pin_c: answered.pin_c,
                replied,
            },
        );
        address.admitted.insert(source);
        counters.answered.fetch_add(1, Ordering::Relaxed);
        // From the knocked address, whichever local address the knock reached.
        let _ = address.gate.send(destination, source, &reply).await;
        let address = address.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(later(replied, budget)).await;
            address.expire(source, id);
        });
    }
}

/// Accepts one handshake per admission, from its source, and nothing else.
async fn accept_handshakes(
    portal: Arc<Portal>,
    endpoint: quinn::Endpoint,
    address: Arc<Address>,
    tunnels: mpsc::UnboundedSender<PitcherTunnel>,
    counters: Arc<PitchCounters>,
    budget: Duration,
    idle: Duration,
) {
    while let Some(incoming) = endpoint.accept().await {
        let source = incoming.remote_address();
        let admission = address
            .pending
            .lock()
            .expect("admission lock")
            .remove(&source);
        let Some(admission) = admission else {
            // A second handshake on one admission, or none at all: nothing is sent.
            incoming.ignore();
            continue;
        };
        let (portal, address, tunnels, counters) = (
            portal.clone(),
            address.clone(),
            tunnels.clone(),
            counters.clone(),
        );
        tokio::spawn(async move {
            let deadline = later(admission.replied, budget);
            let outcome =
                tokio::time::timeout_at(deadline, handshake(&portal, incoming, &admission, idle))
                    .await
                    .unwrap_or_else(|_| Err(Error::new(Failure::DeadlineExceeded, "handshake")));
            // The tunnel key leaves with the admission once the handshake ends either way.
            drop(admission);
            match outcome {
                Ok(tunnel) => {
                    counters.tunnels.fetch_add(1, Ordering::Relaxed);
                    let connection = tunnel.connection.clone();
                    let _ = tunnels.send(tunnel);
                    connection.closed().await;
                }
                Err(_) => {
                    counters.failed_handshakes.fetch_add(1, Ordering::Relaxed);
                }
            }
            // The admission covers the connection's own closing packets.
            tokio::time::sleep(CLOSE_GRACE).await;
            address.admitted.remove(&source);
        });
    }
}

/// `accept(admission)`: the full TLS 1.3 handshake under the admission's keys, completed only
/// while the Portal and the window's publication are active.
async fn handshake(
    portal: &Portal,
    incoming: quinn::Incoming,
    admission: &Admission,
    idle: Duration,
) -> Result<PitcherTunnel, Error> {
    let (config, check) = admission.tunnel_key.accept_config(admission.pin_c, idle);
    let connection = incoming
        .accept_with(Arc::new(config))
        .map_err(|error| Error::new(Failure::InvalidState, error.to_string()))?
        .await
        .map_err(|error| {
            let failure = if check.mismatched() {
                Failure::PeerNotAuthorized
            } else {
                Failure::InvalidState
            };
            Error::new(failure, error.to_string())
        })?;
    {
        // Serialized with retirement: a retired or expired publication never yields a tunnel.
        let publication = &admission.publication;
        let rounds = publication.rounds.lock().expect("publication lock");
        if rounds.is_none() || Instant::now() >= publication.expires || !portal.is_open() {
            connection.close(H3_NO_ERROR.into(), b"");
            return Err(Error::new(
                Failure::PublicationInactive,
                "retired before the handshake completed",
            ));
        }
    }
    let h3 = h3::server::builder()
        .send_grease(false)
        .build(h3_quinn::Connection::new(connection.clone()))
        .await
        .map_err(Error::tunnel)?;
    Ok(PitcherTunnel {
        window: admission.window,
        connection,
        h3,
    })
}
