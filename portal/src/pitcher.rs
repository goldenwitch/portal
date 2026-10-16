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
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{
    Error, OsEntropy, Portal,
    dropspot::DropspotWriter,
    gate::{Admitted, Datagram, Gate},
    platform::{later, seconds_ms},
    state::{Cell, Component, Guard, Observed, Settles, Sink, counts},
    transport::TunnelKey,
    tunnel::{H3_NO_ERROR, PitcherTunnel},
};

/// How many unread datagrams an address queues before it drops more.
const KNOCK_QUEUE: usize = 1024;

/// How long a source stays admitted after its handshake fails or its tunnel closes, so QUIC's
/// closing packets still reach it: the gate sends nothing to a source it no longer admits.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// Where a publication is in its life. It leaves `Active` once, by the first end that comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationPhase {
    /// Emitting rounds; its live windows answer knocks.
    Active,
    /// Retired by its holder, or with its Portal.
    Retired,
    /// `publication_lifetime_seconds` passed on the portal clock.
    Expired,
    /// It emitted the last round a publication may.
    Exhausted,
}

/// A publication's state. It settles once the publication has ended and every write it
/// launched has an outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationState {
    /// Decided under the rounds lock, before its effect: once not `Active`, no round is emitted
    /// and no window answers.
    pub phase: PublicationPhase,
    pub writes: WriteTelemetry,
    /// The witnessed time of the last round, published with it.
    pub last_witnessed_ms: Option<i64>,
    /// When the next round is due on the portal clock; `None` once not `Active`.
    pub next_due_ms: Option<i64>,
}

impl Settles for PublicationState {
    fn is_settled(&self) -> bool {
        self.phase != PublicationPhase::Active && self.writes.settled() == self.writes.launched
    }
}

impl Component for PublicationState {
    type Counts = WriteTelemetry;

    fn counts(&self) -> &WriteTelemetry {
        &self.writes
    }
}

/// The outcomes of a publication's writes, which are telemetry only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WriteTelemetry {
    /// Rounds emitted.
    pub rounds: u64,
    /// Rounds that failed and wrote nothing.
    pub unwritten_rounds: u64,
    /// Writes launched, published with their round before any of them is spawned.
    pub launched: u64,
    /// Writes a Dropspot stored with `204 No Content`, published once the status arrived.
    pub stored: u64,
    /// Writes a Dropspot answered with another status.
    pub refused: u64,
    /// Writes that ended in an error or passed their deadline.
    pub failed: u64,
}

counts!(WriteTelemetry {
    rounds,
    unwritten_rounds,
    launched,
    stored,
    refused,
    failed
});

impl WriteTelemetry {
    /// Writes with an outcome: exactly one each for every launched write, in time.
    pub fn settled(&self) -> u64 {
        self.stored + self.refused + self.failed
    }
}

/// A publication's rounds and windows, shared with the knocks that may name them.
pub(crate) struct PublicationShared {
    pub(crate) id: [u8; 32],
    /// `None` once ended: the windows and their keys are forgotten.
    rounds: Mutex<Option<Rounds>>,
    /// When it expires on the portal clock.
    expires_ms: i64,
    state: Cell<PublicationState>,
}

impl PublicationShared {
    /// Ends the publication, unless it already ended: no more rounds, and its windows answer no
    /// knocks.
    pub(crate) fn end(&self, phase: PublicationPhase) {
        let mut rounds = self.rounds.lock().expect("publication lock");
        self.end_locked(&mut rounds, phase);
    }

    fn end_locked(&self, rounds: &mut Option<Rounds>, phase: PublicationPhase) {
        rounds.take();
        self.state.update(|state| {
            if state.phase == PublicationPhase::Active {
                state.phase = phase;
                state.next_due_ms = None;
            }
        });
    }
}

/// A publication the pitcher keeps active; dropping it retires it.
pub struct Publication {
    portal: Arc<Portal>,
    shared: Arc<PublicationShared>,
    task: JoinHandle<()>,
}

impl Publication {
    pub fn state(&self) -> Observed<PublicationState> {
        self.shared.state.observe()
    }

    /// Ends the publication: no more rounds, and its windows answer no knocks. Idempotent.
    pub fn retire(&self) {
        unregister(&self.portal, &self.shared);
        self.shared.end(PublicationPhase::Retired);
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
            .field("state", &self.shared.state.now())
            .finish()
    }
}

fn unregister(portal: &Portal, shared: &Arc<PublicationShared>) {
    portal
        .publications
        .lock()
        .expect("publication lock")
        .retain(|publication| !Arc::ptr_eq(publication, shared));
}

/// What the pitcher's addresses have read and answered, recorded only locally. Every datagram
/// read from a source no knock admitted gets exactly one verdict, published with it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PitchTelemetry {
    /// Datagrams read from sources no knock admitted.
    pub datagrams: u64,
    /// Datagrams dropped unjudged because the knock queue was full.
    pub dropped: u64,
    /// Datagrams that failed the size check.
    pub malformed: u64,
    /// Datagrams no live window's key made.
    pub unkeyed: u64,
    /// Knocks for a window that had already answered one.
    pub spent: u64,
    /// Valid knocks for which no tunnel key could be drawn; their windows are spent.
    pub no_tunnel_key: u64,
    /// Knocks answered, published under the window's lock before the admission and the reply.
    pub answered: u64,
    /// QUIC handshakes from an admitted source with no admission left; nothing is sent.
    pub ignored_handshakes: u64,
    /// Admitted handshakes that failed or passed their deadline.
    pub failed_handshakes: u64,
    /// The failed handshakes whose peer did not hold the pinned key.
    pub unauthorized_handshakes: u64,
    /// Ready tunnels, published before `accept` can return them.
    pub tunnels: u64,
}

counts!(PitchTelemetry {
    datagrams,
    dropped,
    malformed,
    unkeyed,
    spent,
    no_tunnel_key,
    answered,
    ignored_handshakes,
    failed_handshakes,
    unauthorized_handshakes,
    tunnels
});

impl PitchTelemetry {
    /// Datagrams judged and not answered.
    pub fn rejected(&self) -> u64 {
        self.malformed + self.unkeyed + self.spent + self.no_tunnel_key
    }
}

/// A pitcher's state. It settles once the pitcher is dropped and every task it ran has ended.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PitcherState {
    pub pitch: PitchTelemetry,
    pub stopped: bool,
}

impl Settles for PitcherState {
    fn is_settled(&self) -> bool {
        self.stopped
    }
}

impl Component for PitcherState {
    type Counts = PitchTelemetry;

    fn counts(&self) -> &PitchTelemetry {
        &self.pitch
    }
}

/// One admission: the source a knock came from, the window it was keyed by, the pitcher's
/// tunnel key, and the catcher's pin.
struct Admission {
    id: u64,
    publication: Arc<PublicationShared>,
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
    state: Observed<PitcherState>,
    _guard: Guard<PitcherState>,
    tasks: Vec<JoinHandle<()>>,
}

impl Pitcher {
    /// Binds a UDP socket at each of `addresses`, where the pitcher reads knocks.
    pub fn bind(portal: &Arc<Portal>, addresses: &[SocketAddr]) -> Result<Self, Error> {
        Self::bind_with(portal, addresses, None)
    }

    /// `bind`, with every counter delta also applied to `sink`.
    pub(crate) fn bind_with(
        portal: &Arc<Portal>,
        addresses: &[SocketAddr],
        sink: Option<Sink<PitchTelemetry>>,
    ) -> Result<Self, Error> {
        let lifecycle = portal.key.manifest().settings().lifecycle;
        let budget = Duration::from_secs(lifecycle.handshake_budget_seconds);
        let idle = Duration::from_secs(lifecycle.idle_timeout_seconds);
        let runtime: Arc<dyn Runtime> = Arc::new(TokioRuntime);
        let cell = Arc::new(Cell::new(PitcherState::default(), sink));
        let guard = Guard::new(cell.clone(), |state| state.stopped = true);
        let (tunnel_sender, tunnels) = mpsc::unbounded_channel();
        let next_admission = Arc::new(AtomicU64::new(0));
        let mut pitcher = Self {
            portal: portal.clone(),
            local: Vec::new(),
            endpoints: Vec::new(),
            tunnels: tokio::sync::Mutex::new(tunnels),
            state: cell.observe(),
            _guard: guard.clone(),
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
                cell.clone(),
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
                guard.clone(),
                next_admission.clone(),
                budget,
            )));
            pitcher.tasks.push(tokio::spawn(accept_handshakes(
                portal.clone(),
                endpoint.clone(),
                address,
                tunnel_sender.clone(),
                guard.clone(),
                budget,
                idle,
            )));
            pitcher.local.push(local);
            pitcher.endpoints.push(endpoint);
        }
        Ok(pitcher)
    }

    pub fn state(&self) -> Observed<PitcherState> {
        self.state.clone()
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
        self.publish_with(addresses, None)
    }

    /// `publish`, with every counter delta also applied to `sink`.
    pub(crate) fn publish_with(
        &self,
        addresses: Vec<SocketAddr>,
        sink: Option<Sink<WriteTelemetry>>,
    ) -> Result<Publication, Error> {
        let portal = &self.portal;
        let lifecycle = portal.key.manifest().settings().lifecycle;
        let (shared, first_due) = {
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
            let now = portal.clock.now_ms();
            let shared = Arc::new(PublicationShared {
                id: *rounds.id(),
                rounds: Mutex::new(Some(rounds)),
                expires_ms: now.saturating_add(seconds_ms(lifecycle.publication_lifetime_seconds)),
                state: Cell::new(
                    PublicationState {
                        phase: PublicationPhase::Active,
                        writes: WriteTelemetry::default(),
                        last_witnessed_ms: None,
                        next_due_ms: Some(now),
                    },
                    sink,
                ),
            });
            publications.push(shared.clone());
            (shared, now)
        };
        let task = tokio::spawn(emit_rounds(
            portal.clone(),
            shared.clone(),
            DropspotWriter::new(portal.key.manifest()),
            first_due,
        ));
        Ok(Publication {
            portal: portal.clone(),
            shared,
            task,
        })
    }

    /// The next ready tunnel, or `None` once the pitcher has stopped.
    pub async fn accept(&self) -> Option<PitcherTunnel> {
        self.tunnels.lock().await.recv().await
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

/// Emits one round each time one falls due on the portal clock while the publication is active,
/// writing each pitch to the Dropspot it was sealed for, all at once and waiting on none.
/// Rounds stay on the grid `first_due + k x round_period_ms`: a round is never early, and a
/// slot missed entirely is skipped rather than doubled up. Between rounds it forgets each
/// window's key as the window stops being live, and the publication's at expiry.
async fn emit_rounds(
    portal: Arc<Portal>,
    shared: Arc<PublicationShared>,
    writer: DropspotWriter,
    first_due: i64,
) {
    let clock = &portal.clock;
    let period = i64::try_from(portal.parameters.round_period_ms)
        .unwrap_or(i64::MAX)
        .max(1);
    let mut due = first_due;
    let mut last_witnessed = i64::MIN;
    loop {
        let window_ends = shared
            .rounds
            .lock()
            .expect("publication lock")
            .as_ref()
            .and_then(Rounds::next_window_end_ms);
        tokio::select! {
            // Expiry first: a round that falls on it is not emitted.
            biased;
            () = clock.sleep_until_ms(shared.expires_ms) => {
                unregister(&portal, &shared);
                shared.end(PublicationPhase::Expired);
                return;
            }
            () = clock.sleep_until_ms(due) => {}
            () = sleep_until_some_ms(clock, window_ends) => {
                if let Some(rounds) = shared.rounds.lock().expect("publication lock").as_mut() {
                    rounds.forget(clock.now_ms());
                }
                continue;
            }
        }
        // Witnessed times strictly increase, so the clamp is only a safeguard.
        let witnessed = clock.now_ms().max(last_witnessed.saturating_add(1));
        last_witnessed = witnessed;
        let late = witnessed.saturating_sub(due).max(0);
        let next_due = due.saturating_add(period.saturating_mul(1 + late / period));
        let round = {
            let mut rounds = shared.rounds.lock().expect("publication lock");
            let Some(active) = rounds.as_mut() else {
                return;
            };
            active.forget(witnessed);
            match active.emit(portal.key.group_key(), witnessed, &mut OsEntropy) {
                Ok(round) => {
                    // Published with the round, before any of its writes is spawned.
                    shared.state.update(|state| {
                        state.writes.rounds += 1;
                        state.writes.launched += round.pitches.len() as u64;
                        state.last_witnessed_ms = Some(witnessed);
                        state.next_due_ms = Some(next_due);
                    });
                    Some(round)
                }
                Err(Failure::PublicationInactive) => {
                    shared.end_locked(&mut rounds, PublicationPhase::Exhausted);
                    drop(rounds);
                    unregister(&portal, &shared);
                    return;
                }
                Err(_) => {
                    shared.state.update(|state| {
                        state.writes.unwritten_rounds += 1;
                        state.next_due_ms = Some(next_due);
                    });
                    None
                }
            }
        };
        due = next_due;
        for (y, pitch) in round.into_iter().flat_map(|round| round.pitches) {
            let writer = writer.clone();
            // Made before the task, so a task dropped before it runs still records its outcome.
            let write = Write {
                publication: shared.clone(),
                outcome: Outcome::Failed,
            };
            tokio::spawn(async move {
                write.record(match writer.write(y, Bytes::from(pitch)).await {
                    Ok(StatusCode::NO_CONTENT) => Outcome::Stored,
                    Ok(_) => Outcome::Refused,
                    Err(_) => Outcome::Failed,
                });
            });
        }
    }
}

/// One launched write. Its outcome is published when it drops, so every launched write has
/// exactly one: failed if its task ends before the Dropspot answered.
struct Write {
    publication: Arc<PublicationShared>,
    outcome: Outcome,
}

#[derive(Clone, Copy)]
enum Outcome {
    Stored,
    Refused,
    Failed,
}

impl Write {
    fn record(mut self, outcome: Outcome) {
        self.outcome = outcome;
    }
}

impl Drop for Write {
    fn drop(&mut self) {
        let outcome = self.outcome;
        self.publication.state.update(|state| match outcome {
            Outcome::Stored => state.writes.stored += 1,
            Outcome::Refused => state.writes.refused += 1,
            Outcome::Failed => state.writes.failed += 1,
        });
    }
}

async fn sleep_until_some_ms(clock: &crate::Clock, ms: Option<i64>) {
    match ms {
        Some(ms) => clock.sleep_until_ms(ms).await,
        None => std::future::pending().await,
    }
}

/// `answer` over every live window of every active publication, publishing the datagram's
/// verdict. For a valid knock it draws the tunnel key and publishes `answered` under the lock of
/// the window's publication, so once that publication ends no answer is counted for it.
fn answer(
    portal: &Portal,
    state: &Cell<PitcherState>,
    datagram: &[u8],
) -> Option<(Arc<PublicationShared>, Answer, TunnelKey)> {
    let verdict = |count: fn(&mut PitchTelemetry)| {
        state.update(|state| {
            state.pitch.datagrams += 1;
            count(&mut state.pitch);
        });
    };
    if datagram.len() != KNOCK_BYTES {
        verdict(|pitch| pitch.malformed += 1);
        return None;
    }
    let now = portal.clock.now_ms();
    let publications = portal
        .publications
        .lock()
        .expect("publication lock")
        .clone();
    for publication in publications {
        if now >= publication.expires_ms {
            continue;
        }
        let mut rounds = publication.rounds.lock().expect("publication lock");
        let Some(rounds) = rounds.as_mut() else {
            continue;
        };
        rounds.forget(now);
        match rounds.answer(datagram, now) {
            None => continue,
            // The window already answered a knock.
            Some(Err(_)) => verdict(|pitch| pitch.spent += 1),
            Some(Ok(answered)) => match TunnelKey::generate() {
                Ok(tunnel_key) => {
                    verdict(|pitch| pitch.answered += 1);
                    return Some((publication.clone(), answered, tunnel_key));
                }
                Err(_) => verdict(|pitch| pitch.no_tunnel_key += 1),
            },
        }
        return None;
    }
    // KnockRejected: no live window's key made it.
    verdict(|pitch| pitch.unkeyed += 1);
    None
}

/// Reads every datagram from a source no knock admitted, and replies only to a valid knock.
async fn answer_knocks(
    portal: Arc<Portal>,
    address: Arc<Address>,
    mut knocks: mpsc::Receiver<Datagram>,
    guard: Guard<PitcherState>,
    next_admission: Arc<AtomicU64>,
    budget: Duration,
) {
    while let Some(Datagram {
        bytes,
        source,
        destination,
    }) = knocks.recv().await
    {
        // A datagram that is not answered is recorded only in the verdict; nothing is sent.
        let Some((publication, answered, tunnel_key)) = answer(&portal, &guard, &bytes) else {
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
    guard: Guard<PitcherState>,
    budget: Duration,
    idle: Duration,
) {
    // Dropped with this task, which aborts every handshake still running.
    let mut handshakes = JoinSet::new();
    loop {
        let incoming = tokio::select! {
            incoming = endpoint.accept() => match incoming {
                Some(incoming) => incoming,
                None => break,
            },
            Some(_) = handshakes.join_next(), if !handshakes.is_empty() => continue,
        };
        let source = incoming.remote_address();
        let admission = address
            .pending
            .lock()
            .expect("admission lock")
            .remove(&source);
        let Some(admission) = admission else {
            // A second handshake on one admission: nothing is sent.
            guard.update(|state| state.pitch.ignored_handshakes += 1);
            incoming.ignore();
            continue;
        };
        let (portal, address, tunnels, guard) = (
            portal.clone(),
            address.clone(),
            tunnels.clone(),
            guard.clone(),
        );
        handshakes.spawn(async move {
            let deadline = later(admission.replied, budget);
            let outcome =
                tokio::time::timeout_at(deadline, handshake(&portal, incoming, &admission, idle))
                    .await
                    .unwrap_or_else(|_| Err(Error::new(Failure::DeadlineExceeded, "handshake")));
            // The tunnel key leaves with the admission once the handshake ends either way.
            drop(admission);
            match outcome {
                Ok(tunnel) => {
                    guard.update(|state| state.pitch.tunnels += 1);
                    drop(guard);
                    let connection = tunnel.connection.clone();
                    let _ = tunnels.send(tunnel);
                    connection.closed().await;
                }
                Err(error) => {
                    let unauthorized = error.failure() == Failure::PeerNotAuthorized;
                    guard.update(|state| {
                        state.pitch.failed_handshakes += 1;
                        if unauthorized {
                            state.pitch.unauthorized_handshakes += 1;
                        }
                    });
                }
            }
            // The admission covers the connection's own closing packets.
            tokio::time::sleep(CLOSE_GRACE).await;
            address.admitted.remove(&source);
        });
    }
    while handshakes.join_next().await.is_some() {}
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
        if rounds.is_none() || portal.clock.now_ms() >= publication.expires_ms || !portal.is_open()
        {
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
