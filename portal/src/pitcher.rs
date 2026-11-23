//! The pitcher: Step 4's publication, Step 6's writes, Step 10's answers, and Step 11's
//! accepted handshakes.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    net::SocketAddr,
    ptr,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use bytes::Bytes;
use http::StatusCode;
use portal_core::{
    failure::Failure,
    knock::{KNOCK_BYTES, Pin, Pins},
    publication::Publication as Rounds,
};
use quinn::{EndpointConfig, Runtime, TokioRuntime};
use tokio::{
    sync::mpsc,
    task::{JoinHandle, JoinSet},
    time::Instant,
};
use zeroize::Zeroizing;

use crate::{
    Error, Member, OsEntropy,
    dropspot::DropspotWriter,
    gate::{Datagram, Gate},
    platform::{later, or_never},
    state::{Cell, Component, Contract, Guard, Observed, Sink, Status, counts},
    transport::TunnelKey,
    tunnel::{H3_NO_ERROR, PitcherTunnel},
};

/// A key that takes the group key's place in discovery.
pub(crate) type DiscoveryKey = Zeroizing<[u8; 32]>;

/// How many unread datagrams an address queues before it drops more: no pitcher can read every
/// datagram of an unbounded flood with `answer`.
const KNOCK_QUEUE: usize = 1024;

/// How long a source stays admitted after its handshake fails or its tunnel closes, so QUIC's
/// closing packets still reach it: the gate sends nothing to a source it no longer admits.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// Where a publication is in its life. It leaves `Active` once, by the first end that comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationStatus {
    /// Emitting rounds; its live windows answer knocks.
    Active,
    /// Retired by its holder, or with its pitcher or its member.
    Retired,
    /// `publication_lifetime_seconds` passed on the portal clock.
    Expired,
    /// It emitted the last round a publication may.
    Exhausted,
}

impl Status for PublicationStatus {
    fn is_valid(self, to: Self) -> bool {
        matches!(
            (self, to),
            (
                Self::Active,
                Self::Retired | Self::Expired | Self::Exhausted
            )
        )
    }
}

/// A publication's state. It settles once the publication has ended and every write it
/// launched has an outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationState {
    /// Changed under the rounds lock, once the rounds are taken: once not `Active`, no round is
    /// emitted and no window answers.
    pub status: PublicationStatus,
    pub writes: WriteTelemetry,
    /// The number of the last round, published with it.
    pub last_round: Option<u64>,
    /// The witnessed time of the last round, published with it.
    pub last_witnessed_ms: Option<i64>,
    /// When the next round is due on the portal clock; `None` once not `Active`.
    pub next_due_ms: Option<i64>,
}

impl Contract for PublicationState {
    type Status = PublicationStatus;

    fn status(&self) -> PublicationStatus {
        self.status
    }

    fn set_status(&mut self, status: PublicationStatus) {
        self.status = status;
    }

    fn is_settled(&self) -> bool {
        self.status != PublicationStatus::Active && self.writes.settled() == self.writes.launched
    }
}

impl Component for PublicationState {
    type Counts = WriteTelemetry;

    fn counts(&self) -> &WriteTelemetry {
        &self.writes
    }
}

/// The outcomes of a publication's writes.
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
    /// The key its pitches are sealed under in place of the group key: a session's
    /// `rejoin_key` (Step 12).
    key: Option<DiscoveryKey>,
    /// `None` once ended: the windows and their keys are forgotten.
    rounds: Mutex<Option<Rounds>>,
    /// The addresses that admitted a knock for one of its windows, changed only under the
    /// rounds lock.
    admitting: Mutex<Vec<Weak<Address>>>,
    /// When it expires on the portal clock.
    expires_ms: i64,
    state: Cell<PublicationState>,
}

impl PublicationShared {
    /// Ends the publication, unless it already ended: `portal` no longer holds it, so its place
    /// is free, and every admission to it whose handshake has not begun has failed, by the time
    /// its status shows the end.
    pub(crate) fn end(self: &Arc<Self>, member: &Member, end: PublicationStatus) {
        member
            .publications
            .lock()
            .expect("publication lock")
            .retain(|publication| !Arc::ptr_eq(publication, self));
        let mut rounds = self.rounds.lock().expect("publication lock");
        rounds.take();
        let admitting = std::mem::take(&mut *self.admitting.lock().expect("publication lock"));
        for address in admitting.iter().filter_map(Weak::upgrade) {
            address.end(self);
        }
        // The first end wins: any later one is an invalid transition.
        let _ = self.state.transition(end, |state| state.next_due_ms = None);
    }

    /// Whether the publication, and its member, are still active: checked under the rounds
    /// lock, so serialized with its end.
    fn is_active(&self, member: &Member) -> bool {
        let rounds = self.rounds.lock().expect("publication lock");
        rounds.is_some() && member.clock.now_ms() < self.expires_ms && member.is_open()
    }

    /// Resolves once the publication has ended.
    async fn ended(&self) {
        let _ = self
            .state
            .observe()
            .until(|state| state.status != PublicationStatus::Active)
            .await;
    }
}

/// A publication the pitcher keeps active; dropping it, or its pitcher, retires it.
pub struct Publication {
    member: Arc<Member>,
    shared: Arc<PublicationShared>,
    task: JoinHandle<()>,
}

impl Publication {
    /// The publication id every pitch of it carries.
    pub fn id(&self) -> &[u8; 32] {
        &self.shared.id
    }

    pub fn state(&self) -> Observed<PublicationState> {
        self.shared.state.observe()
    }

    /// Ends the publication as `Retired`. Idempotent.
    pub fn retire(&self) {
        self.shared.end(&self.member, PublicationStatus::Retired);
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
    /// Knocks answered, published before the admission and the reply.
    pub answered: u64,
    /// QUIC handshakes from an admitted source with no admission left; nothing is sent.
    pub ignored_handshakes: u64,
    /// Admitted handshakes that failed or passed their deadline, begun or not.
    pub failed_handshakes: u64,
    /// The failed handshakes whose peer's key lacked the pin its knock carried.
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

/// Where a pitcher is in its life.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PitcherStatus {
    /// Reading knocks at its addresses, answering valid ones, and accepting the handshakes they
    /// admit.
    #[default]
    Answering,
    /// The member retired: every knock is unkeyed.
    Retired,
    /// Dropped: its publications are retired, its tasks aborted, and its endpoints closed.
    Stopping,
    /// Every task it ran has ended.
    Stopped,
}

impl Status for PitcherStatus {
    fn is_valid(self, to: Self) -> bool {
        matches!(
            (self, to),
            (Self::Answering, Self::Retired)
                | (Self::Answering | Self::Retired, Self::Stopping)
                | (Self::Stopping, Self::Stopped)
        )
    }
}

/// A pitcher's state. It settles once `Stopped`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PitcherState {
    pub status: PitcherStatus,
    pub pitch: PitchTelemetry,
}

impl Contract for PitcherState {
    type Status = PitcherStatus;

    fn status(&self) -> PitcherStatus {
        self.status
    }

    fn set_status(&mut self, status: PitcherStatus) {
        self.status = status;
    }

    fn is_settled(&self) -> bool {
        self.status == PitcherStatus::Stopped
    }
}

impl Component for PitcherState {
    type Counts = PitchTelemetry;

    fn counts(&self) -> &PitchTelemetry {
        &self.pitch
    }
}

/// Step 10's admission, keyed by its source.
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
    pending: Mutex<HashMap<SocketAddr, Admission>>,
    /// The pitcher's state, where an admission that ends with its publication gets its verdict.
    state: Arc<Cell<PitcherState>>,
}

impl Address {
    /// Admits `source` for `admission`, under the rounds lock of its publication, so the
    /// admission ends with that publication.
    fn admit(self: &Arc<Self>, source: SocketAddr, admission: Admission) {
        let mut admitting = admission
            .publication
            .admitting
            .lock()
            .expect("publication lock");
        if !admitting
            .iter()
            .any(|address| ptr::eq(address.as_ptr(), Arc::as_ptr(self)))
        {
            admitting.push(Arc::downgrade(self));
        }
        drop(admitting);
        self.pending
            .lock()
            .expect("admission lock")
            .insert(source, admission);
        self.gate.admitted.insert(source);
    }

    /// Fails every admission to `publication` whose handshake has not begun, and drops it with
    /// its source's admission: the publication has ended.
    fn end(&self, publication: &PublicationShared) {
        let mut ended = 0;
        self.pending
            .lock()
            .expect("admission lock")
            .retain(|source, admission| {
                let ends = ptr::eq(Arc::as_ptr(&admission.publication), publication);
                if ends {
                    self.gate.admitted.remove(source);
                    ended += 1;
                }
                !ends
            });
        if ended > 0 {
            self.state
                .update(|state| state.pitch.failed_handshakes += ended);
            self.state.fail(Failure::PublicationInactive);
        }
    }

    /// Drops admission `id` unless its handshake began, and with it the source's admission.
    /// Returns whether it did.
    fn expire(&self, source: SocketAddr, id: u64) -> bool {
        let mut pending = self.pending.lock().expect("admission lock");
        let expired = pending
            .get(&source)
            .is_some_and(|admission| admission.id == id);
        if expired {
            pending.remove(&source);
            self.gate.admitted.remove(&source);
        }
        expired
    }
}

/// The pitcher of a member: its addresses, and the publications that advertise them.
pub struct Pitcher {
    member: Arc<Member>,
    local: Vec<SocketAddr>,
    endpoints: Vec<quinn::Endpoint>,
    tunnels: tokio::sync::Mutex<mpsc::UnboundedReceiver<PitcherTunnel>>,
    guard: Guard<PitcherState>,
    tasks: Vec<JoinHandle<()>>,
    /// The publications it made, which end with it: their windows seal its addresses.
    publications: Mutex<Vec<Weak<PublicationShared>>>,
}

impl Pitcher {
    /// `Member::pitcher`, with every counter delta also applied to `sink`.
    pub(crate) fn bind(
        member: &Arc<Member>,
        addresses: &[SocketAddr],
        sink: Option<Sink<PitchTelemetry>>,
    ) -> Result<Self, Error> {
        let lifecycle = member.key.manifest().settings().lifecycle;
        let budget = Duration::from_secs(lifecycle.handshake_budget_seconds);
        let idle = Duration::from_secs(lifecycle.idle_timeout_seconds);
        let runtime: Arc<dyn Runtime> = Arc::new(TokioRuntime);
        let cell = Arc::new(Cell::new(PitcherState::default(), sink));
        let guard = Guard::new(cell.clone(), PitcherStatus::Stopped);
        let (tunnel_sender, tunnels) = mpsc::unbounded_channel();
        let mut pitcher = Self {
            member: member.clone(),
            local: Vec::new(),
            endpoints: Vec::new(),
            tunnels: tokio::sync::Mutex::new(tunnels),
            guard: guard.clone(),
            tasks: Vec::new(),
            publications: Mutex::new(Vec::new()),
        };
        for address in addresses {
            let bind_error = |error: std::io::Error| {
                Error::new(Failure::InvalidState, format!("bind {address}: {error}"))
            };
            let socket = std::net::UdpSocket::bind(address).map_err(bind_error)?;
            let local = socket.local_addr().map_err(bind_error)?;
            let (knock_sender, knocks) = mpsc::channel(KNOCK_QUEUE);
            let gate = Arc::new(Gate::new(
                runtime.wrap_udp_socket(socket).map_err(bind_error)?,
                knock_sender,
                cell.clone(),
            ));
            // QUIC needs a server configuration to see a handshake at all; each admitted
            // handshake replaces it with one for its own keys, so this one never completes.
            let unreachable = TunnelKey::generate(member.parameters.protocol.pin)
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
                pending: Mutex::new(HashMap::new()),
                state: cell.clone(),
            });
            pitcher.tasks.push(tokio::spawn(answer_knocks(
                member.clone(),
                address.clone(),
                knocks,
                guard.clone(),
                budget,
            )));
            pitcher.tasks.push(tokio::spawn(accept_handshakes(
                member.clone(),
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
        let (member, retired) = (member.clone(), guard);
        pitcher.tasks.push(tokio::spawn(async move {
            member.retired().await;
            // For a pitcher dropped first, this is an invalid transition.
            let _ = retired.transition(PitcherStatus::Retired, |_| {});
        }));
        Ok(pitcher)
    }

    pub fn state(&self) -> Observed<PitcherState> {
        self.guard.observe()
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
        self.publish_with(addresses, None, None)
    }

    /// `publish`, with every counter delta also applied to `sink`, and its pitches sealed
    /// under `key` in place of the group key when there is one.
    pub(crate) fn publish_with(
        &self,
        addresses: Vec<SocketAddr>,
        sink: Option<Sink<WriteTelemetry>>,
        key: Option<DiscoveryKey>,
    ) -> Result<Publication, Error> {
        let member = &self.member;
        let lifecycle = member.key.manifest().settings().lifecycle;
        let (shared, first_due) = {
            let mut publications = member.publications.lock().expect("publication lock");
            if !member.is_open() {
                return Err(Error::new(
                    Failure::PublicationInactive,
                    "the member is retired",
                ));
            }
            if publications.len() as u64 >= lifecycle.max_active_publications {
                return Err(Error::new(
                    Failure::CapacityExceeded,
                    "max_active_publications publications are active",
                ));
            }
            let rounds = Rounds::new(member.parameters, addresses, &mut OsEntropy)
                .map_err(|failure| Error::new(failure, "publish"))?;
            member.record_publication(*rounds.id());
            let now = member.clock.now_ms();
            let shared = Arc::new(PublicationShared {
                id: *rounds.id(),
                key,
                rounds: Mutex::new(Some(rounds)),
                admitting: Mutex::new(Vec::new()),
                expires_ms: now.saturating_add(
                    i64::try_from(lifecycle.publication_lifetime_seconds.saturating_mul(1_000))
                        .unwrap_or(i64::MAX),
                ),
                state: Cell::new(
                    PublicationState {
                        status: PublicationStatus::Active,
                        writes: WriteTelemetry::default(),
                        last_round: None,
                        last_witnessed_ms: None,
                        next_due_ms: Some(now),
                    },
                    sink,
                ),
            });
            publications.push(shared.clone());
            (shared, now)
        };
        let mut made = self.publications.lock().expect("publication lock");
        made.retain(|publication| publication.strong_count() > 0);
        made.push(Arc::downgrade(&shared));
        drop(made);
        let task = tokio::spawn(emit_rounds(
            member.clone(),
            shared.clone(),
            DropspotWriter::new(member.key.manifest()),
            first_due,
        ));
        Ok(Publication {
            member: member.clone(),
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
        let made = self.publications.get_mut().expect("publication lock");
        for publication in made.iter().filter_map(Weak::upgrade) {
            publication.end(&self.member, PublicationStatus::Retired);
        }
        let stopping = self.guard.transition(PitcherStatus::Stopping, |_| {});
        debug_assert!(stopping.is_ok(), "{stopping:?}");
        for task in &self.tasks {
            task.abort();
        }
        for endpoint in &self.endpoints {
            endpoint.close(H3_NO_ERROR.into(), b"");
        }
    }
}

/// Emits one round each time one falls due on the portal clock while the publication is active,
/// and writes it (Step 6). Rounds stay on the grid `first_due + k x round_period_ms`: a round is
/// never early, and a slot missed entirely is skipped rather than doubled up. Between rounds it
/// forgets each window's key as the window stops being live (Step 10), and the publication's at
/// expiry.
async fn emit_rounds(
    member: Arc<Member>,
    shared: Arc<PublicationShared>,
    writer: DropspotWriter,
    first_due: i64,
) {
    let clock = &member.clock;
    let period = i64::try_from(member.parameters.round_period_ms)
        .unwrap_or(i64::MAX)
        .max(1);
    let mut due = first_due;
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
                shared.end(&member, PublicationStatus::Expired);
                return;
            }
            () = clock.sleep_until_ms(due) => {}
            () = or_never(window_ends.map(|ms| clock.sleep_until_ms(ms))) => {
                if let Some(rounds) = shared.rounds.lock().expect("publication lock").as_mut() {
                    rounds.forget(clock.now_ms());
                }
                continue;
            }
        }
        let witnessed = clock.now_ms();
        let late = witnessed.saturating_sub(due).max(0);
        let next_due = due.saturating_add(period.saturating_mul(1 + late / period));
        let round = {
            let mut rounds = shared.rounds.lock().expect("publication lock");
            let Some(active) = rounds.as_mut() else {
                return;
            };
            let key = shared.key.as_deref().unwrap_or(member.key.group_key());
            match active.emit(key, witnessed, &mut OsEntropy) {
                Ok(round) => {
                    shared.state.update(|state| {
                        state.writes.rounds += 1;
                        state.writes.launched += round.pitches.len() as u64;
                        state.last_round = Some(round.r);
                        state.last_witnessed_ms = Some(witnessed);
                        state.next_due_ms = Some(next_due);
                    });
                    Some(round)
                }
                Err(Failure::PublicationInactive) => {
                    // `end` takes the rounds lock itself.
                    drop(rounds);
                    shared.end(&member, PublicationStatus::Exhausted);
                    return;
                }
                Err(failure) => {
                    shared.state.update(|state| {
                        state.writes.unwritten_rounds += 1;
                        state.next_due_ms = Some(next_due);
                    });
                    shared.state.fail(failure);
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
                outcome: |writes| writes.failed += 1,
            };
            tokio::spawn(async move {
                // The task owns the whole write, not a copy of its outcome.
                let mut write = write;
                write.outcome = match writer.write(y, Bytes::from(pitch)).await {
                    Ok(StatusCode::NO_CONTENT) => |writes| writes.stored += 1,
                    Ok(_) => |writes| writes.refused += 1,
                    Err(_) => |writes| writes.failed += 1,
                };
            });
        }
    }
}

/// One launched write. Its outcome is published when it drops: failed if its task ends before
/// the Dropspot answered.
struct Write {
    publication: Arc<PublicationShared>,
    outcome: fn(&mut WriteTelemetry),
}

impl Drop for Write {
    fn drop(&mut self) {
        self.publication
            .state
            .update(|state| (self.outcome)(&mut state.writes));
    }
}

/// `answer` over every live window of every active publication, publishing the datagram's
/// verdict. For a valid knock it draws the tunnel key, publishes `answered`, and admits `source`
/// at `address` as admission `id`, all under the lock of the window's publication, so once that
/// publication ends no knock is answered or admitted for it. Returns the reply, and when it was
/// made.
fn answer(
    member: &Member,
    address: &Arc<Address>,
    datagram: &[u8],
    source: SocketAddr,
    id: u64,
) -> Option<([u8; KNOCK_BYTES], Instant)> {
    let state = &address.state;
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
    let now = member.clock.now_ms();
    let publications = member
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
        match rounds.answer(datagram, now) {
            None => continue,
            Some(Err(_)) => verdict(|pitch| pitch.spent += 1),
            Some(Ok(answered)) => match TunnelKey::generate(member.parameters.protocol.pin) {
                Ok(tunnel_key) => {
                    verdict(|pitch| pitch.answered += 1);
                    let reply = answered.knock_key.reply(&answered.pin_c, tunnel_key.pin());
                    let replied = Instant::now();
                    let admission = Admission {
                        id,
                        publication: publication.clone(),
                        window: answered.w,
                        tunnel_key,
                        pin_c: answered.pin_c,
                        replied,
                    };
                    address.admit(source, admission);
                    return Some((reply, replied));
                }
                Err(_) => {
                    // The platform drew no tunnel key: the window is spent for nothing.
                    verdict(|pitch| pitch.no_tunnel_key += 1);
                    state.fail(Failure::InvalidState);
                }
            },
        }
        return None;
    }
    // KnockRejected.
    verdict(|pitch| pitch.unkeyed += 1);
    None
}

/// Answers the datagrams the gate queues at one address, and fails each admission whose
/// handshake has not begun once the handshake budget runs out.
async fn answer_knocks(
    member: Arc<Member>,
    address: Arc<Address>,
    mut knocks: mpsc::Receiver<Datagram>,
    guard: Guard<PitcherState>,
    budget: Duration,
) {
    let mut next_admission = 0u64;
    // Every admission has the same budget, so they fall due in the order they were made.
    let mut expiries = VecDeque::new();
    loop {
        let due = expiries.front().map(|&(at, _, _)| at);
        let datagram = tokio::select! {
            datagram = knocks.recv() => datagram,
            () = or_never(due.map(tokio::time::sleep_until)) => {
                if let Some((_, source, id)) = expiries.pop_front()
                    && address.expire(source, id)
                {
                    guard.update(|state| state.pitch.failed_handshakes += 1);
                    guard.fail(Failure::DeadlineExceeded);
                }
                continue;
            }
        };
        let Some(Datagram {
            bytes,
            source,
            destination,
        }) = datagram
        else {
            break;
        };
        let id = next_admission;
        let Some((reply, replied)) = answer(&member, &address, &bytes, source, id) else {
            continue;
        };
        next_admission = next_admission.wrapping_add(1);
        // A reply that cannot leave from the knocked address is not sent, and its admission
        // fails at its deadline.
        if address
            .gate
            .send(destination, source, &reply)
            .await
            .is_err()
        {
            guard.fail(Failure::InvalidState);
        }
        expiries.push_back((later(replied, budget), source, id));
    }
}

/// Accepts one handshake per admission, from its source, and nothing else.
async fn accept_handshakes(
    member: Arc<Member>,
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
            guard.update(|state| state.pitch.ignored_handshakes += 1);
            incoming.ignore();
            continue;
        };
        let (member, address, tunnels, guard) = (
            member.clone(),
            address.clone(),
            tunnels.clone(),
            guard.clone(),
        );
        handshakes.spawn(async move {
            let deadline = later(admission.replied, budget);
            let outcome =
                tokio::time::timeout_at(deadline, handshake(&member, incoming, &admission, idle))
                    .await
                    .unwrap_or_else(|_| Err(Error::new(Failure::DeadlineExceeded, "handshake")));
            // The tunnel key leaves with the admission once the handshake ends either way.
            drop(admission);
            match outcome {
                Ok(tunnel) => {
                    guard.update(|state| state.pitch.tunnels += 1);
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
                    guard.fail(error.failure());
                }
            }
            tokio::time::sleep(CLOSE_GRACE).await;
            address.gate.admitted.remove(&source);
        });
    }
    while handshakes.join_next().await.is_some() {}
}

/// Step 11's `accept(admission)`, while the admission's publication and its member are active.
async fn handshake(
    member: &Member,
    incoming: quinn::Incoming,
    admission: &Admission,
    idle: Duration,
) -> Result<PitcherTunnel, Error> {
    let publication = &admission.publication;
    let inactive = |when: &str| {
        Error::new(
            Failure::PublicationInactive,
            format!("the publication ended {when}"),
        )
    };
    // Before TLS uses the tunnel key: an ended publication's handshake gets no packet.
    if !publication.is_active(member) {
        incoming.ignore();
        return Err(inactive("before the handshake began"));
    }
    let (config, check) = admission.tunnel_key.accept_config(admission.pin_c, idle);
    let connecting = incoming
        .accept_with(Arc::new(config))
        .map_err(|error| Error::new(Failure::InvalidState, error.to_string()))?;
    let connection = tokio::select! {
        biased;
        // Dropping the handshake closes it.
        () = publication.ended() => return Err(inactive("during the handshake")),
        connected = connecting => {
            connected.map_err(|error| Error::new(check.failure(), error.to_string()))?
        }
    };
    let ready = Instant::now();
    // Serialized with retirement: a retired or expired publication never yields a tunnel.
    if !publication.is_active(member) {
        connection.close(H3_NO_ERROR.into(), b"");
        return Err(inactive("as the handshake completed"));
    }
    let h3 = h3::server::builder()
        .send_grease(false)
        .build(h3_quinn::Connection::new(connection.clone()))
        .await
        .map_err(Error::tunnel)?;
    Ok(PitcherTunnel {
        window: admission.window,
        pins: Pins {
            catcher: admission.pin_c,
            pitcher: *admission.tunnel_key.pin(),
        },
        ready,
        connection,
        h3,
    })
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use portal_core::{
        knock::KnockKey, manifest::Manifest, observe::Observer, pitch,
        portal_key::GROUP_SECRET_BYTES,
    };

    use super::*;
    use crate::PortalKey;

    #[tokio::test]
    async fn no_admission_outlives_its_stopped_pitcher() {
        let manifest = Manifest::from_files(
            include_bytes!("../../communities/loopback.community"),
            include_bytes!("../../communities/loopback.hash"),
        )
        .unwrap();
        let mut secret = [7; GROUP_SECRET_BYTES];
        let key = PortalKey::from_secret(manifest, "test".to_owned(), &mut secret).unwrap();
        let member = Member::from_key(key).unwrap();
        let pitcher = member
            .pitcher(&[SocketAddr::from((Ipv4Addr::LOCALHOST, 0))])
            .unwrap();
        let address = pitcher.local_addresses()[0];

        // A publication whose rounds the test emits and opens itself, so it holds a live
        // window's key.
        let parameters = member.parameters;
        let group_key = member.key.group_key();
        let mut rounds = Rounds::new(parameters, vec![address], &mut OsEntropy).unwrap();
        let now = member.clock.now_ms();
        let (mut opened, mut discoveries) = (Vec::new(), Vec::new());
        let mut observer = Observer::new(parameters);
        for witnessed in now..now + parameters.window_rounds as i64 {
            let round = rounds.emit(group_key, witnessed, &mut OsEntropy).unwrap();
            for (y, slot) in round.pitches {
                opened.push(pitch::open(group_key, y, &slot, &parameters).unwrap());
                discoveries.extend(observer.observe(opened.last().unwrap(), &opened));
            }
        }
        let shared = Arc::new(PublicationShared {
            id: *rounds.id(),
            key: None,
            rounds: Mutex::new(Some(rounds)),
            admitting: Mutex::new(Vec::new()),
            expires_ms: i64::MAX,
            state: Cell::new(
                PublicationState {
                    status: PublicationStatus::Active,
                    writes: WriteTelemetry::default(),
                    last_round: None,
                    last_witnessed_ms: None,
                    next_due_ms: None,
                },
                None,
            ),
        });
        member.publications.lock().unwrap().push(shared.clone());

        let tunnel_key = TunnelKey::generate(parameters.protocol.pin).unwrap();
        let knock =
            KnockKey::new(&discoveries[0].key, &parameters.protocol).knock(tunnel_key.pin());
        let socket = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        socket.send_to(&knock, address).await.unwrap();
        let mut state = pitcher.state();
        state
            .until(|state| state.pitch.answered >= 1)
            .await
            .unwrap();
        // The test, the member, and the admission, whose handshake budget has far to run.
        let held = Arc::strong_count(&shared);

        drop(pitcher);
        assert_eq!(state.settled().await.status, PitcherStatus::Stopped);
        assert_eq!(
            Arc::strong_count(&shared),
            held - 1,
            "the admission is gone"
        );
    }
}
