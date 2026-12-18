// SPDX-License-Identifier: BUSL-1.1
//! A community deployed on loopback for tests: Dropspots at 127.0.0.2 and up, all on one port,
//! and identical copies of one group's `PortalKey`.

use std::{
    collections::{HashSet, VecDeque},
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use portal::{
    GROUP_SECRET_BYTES, Observed, OsEntropy, PortalKey, Surface,
    core::{
        extensions::Extensions,
        knock::{KnockKey, Pin},
        observe::{Discovery, Observer},
        parameters::Parameters,
        pitch::{self, Pitch},
        publication::Publication as Rounds,
    },
    manifest::{
        Community, Dropspot as Listed, Host, Lifecycle, Manifest, ManifestSettings, Quorum,
        Session, Version,
    },
    testing::{
        CatcherTunnel, DropspotReader, DropspotWriter, Member, Pitcher, PitcherTunnel, Publication,
        PublicationState, TunnelKey,
        bytes::{BufMut, Bytes},
        dropspot_client, h3, h3_quinn, http, quinn,
    },
};
use portal_dropspot::{Dropspot, Settings};
use tokio::{net::UdpSocket, task::JoinHandle};
use zeroize::Zeroizing;

use super::watchdog::{Dog, WATCHDOG};

/// A small, fast community of `dropspots` Dropspots at `port`.
pub fn settings(dropspots: usize, port: u16) -> ManifestSettings {
    ManifestSettings {
        name: "urn:portal:test:loopback".to_owned(),
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        dropspots: (0..dropspots)
            .map(|index| Listed {
                host: Host::Ipv4(dropspot_ip(index)),
            })
            .collect(),
        community: Community {
            slots_per_dropspot: 8,
            slot_size_bytes: 4096,
            dropspots_written_per_round: dropspots as u64,
            dropspots_read_per_poll: dropspots as u64,
            journal_entries: 32,
            opened_journal_entries: 256,
            window_rounds: 3,
            round_period_ms: 100,
            // A window found during a test answers a knock for as long as the test may run.
            knock_lifetime_ms: WATCHDOG.as_millis() as u64,
            dial_address_limit: 4,
            request_deadline_ms: 2_000,
            well_known_port: port,
            write_path: "/dropspot/write".to_owned(),
            read_path: "/dropspot/read".to_owned(),
            quorum: Quorum {
                numerator: 1,
                denominator: 2,
            },
            round_quorum: Quorum {
                numerator: 2,
                denominator: 3,
            },
        },
        lifecycle: Lifecycle::from_ordered([600, 10, 10, 10, 4]),
        session: Session::from_ordered([16, 1 << 20, 1 << 20, 1 << 24]),
        extensions: Extensions::none(),
    }
}

pub fn dropspot_ip(index: usize) -> Ipv4Addr {
    Ipv4Addr::new(127, 0, 0, 2 + index as u8)
}

/// A community and its running Dropspots.
pub struct Deployed {
    pub manifest: Manifest,
    pub dropspots: Vec<Dropspot>,
}

/// Binds `count` things, one at each Dropspot address and all on one port that is free at every
/// address: the port, and each thing in index order.
fn on_one_port<T>(
    count: usize,
    bind: impl Fn(SocketAddr) -> std::io::Result<T>,
    port_of: impl Fn(&T) -> u16,
) -> (u16, Vec<T>) {
    for _ in 0..20 {
        let first = bind(SocketAddr::from((dropspot_ip(0), 0))).expect("a loopback address binds");
        let port = port_of(&first);
        let mut bound = vec![first];
        for index in 1..count {
            match bind(SocketAddr::from((dropspot_ip(index), port))) {
                Ok(next) => bound.push(next),
                Err(_) => break,
            }
        }
        if bound.len() == count {
            return (port, bound);
        }
    }
    panic!("no port was free on every loopback Dropspot address");
}

/// Serves `count` Dropspots on one free port and mints the community that lists them, after
/// `adjust` changes its settings.
pub fn deploy(count: usize, adjust: impl Fn(&mut ManifestSettings)) -> Deployed {
    let mut listed = settings(count, 0);
    adjust(&mut listed);
    let served = Settings::of(&listed.community);
    let (port, dropspots) = on_one_port(
        count,
        |address| Dropspot::serve(address, served.clone()),
        |dropspot| dropspot.local_addr().unwrap().port(),
    );
    listed.community.well_known_port = port;
    Deployed {
        manifest: Manifest::new(listed).unwrap(),
        dropspots,
    }
}

/// A community whose `count` Dropspots never answer: a UDP socket is bound at each of their
/// addresses, all on one port, after `adjust` changes its settings. The sockets are never read
/// and stay bound until the test process exits, so a request to one gets no packet back, not even
/// an ICMP port unreachable.
pub fn silent(count: usize, adjust: impl Fn(&mut ManifestSettings)) -> Manifest {
    let (port, sockets) = on_one_port(count, std::net::UdpSocket::bind, |socket| {
        socket.local_addr().unwrap().port()
    });
    sockets.leak();
    let mut listed = settings(count, 0);
    adjust(&mut listed);
    listed.community.well_known_port = port;
    Manifest::new(listed).unwrap()
}

/// A new group's `PortalKey`.
pub fn group(manifest: &Manifest, label: &str) -> PortalKey {
    let mut secret = [0; GROUP_SECRET_BYTES];
    getrandom::fill(&mut secret).unwrap();
    PortalKey::from_secret(manifest.clone(), label.to_owned(), &mut secret).unwrap()
}

/// `N` runtime Portals of one group, each turned from a copy of one key file.
pub fn members<const N: usize>(manifest: &Manifest) -> [Arc<Member>; N] {
    let file = group(manifest, "test-group").to_file();
    std::array::from_fn(|_| Member::from_key(PortalKey::from_file(&file).unwrap()))
}

/// A pitcher of `portal` bound to loopback and publishing its address, both shown.
pub fn publishing(dog: &Dog, member: &Arc<Member>) -> (Pitcher, Publication) {
    let pitcher = member.pitcher(&[loopback()]).unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    dog.show("the pitcher", pitcher.state());
    dog.show("the publication", publication.state());
    (pitcher, publication)
}

pub fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// Where a pipe can be reached in a test: knocks read at an address of loopback.
pub fn surface() -> Surface {
    Surface::listen(&[loopback()])
}

/// A pitcher by hand: writes each round of `rounds`, sealed under `portal`'s group, to its
/// community's Dropspots, one round after another, until the task is aborted. It yields after
/// each round, so the abort, or the runtime's shutdown, ends it even when every write fails
/// without waiting.
pub fn emitting(member: &Member, rounds: Arc<Mutex<Rounds>>) -> JoinHandle<()> {
    let group_key = Zeroizing::new(*member.key().group_key());
    let writer = DropspotWriter::new(member.key().manifest());
    tokio::spawn(async move {
        for witnessed in 1..=i64::MAX {
            let round = lock(&rounds).emit(&group_key, witnessed, &mut OsEntropy);
            for (y, pitch) in round.unwrap().pitches {
                let _ = writer.write(y, Bytes::from(pitch)).await;
            }
            tokio::task::yield_now().await;
        }
    })
}

/// A catcher's discovery done by hand, in sweeps driven by one publication's progress: when a
/// sweep turns up nothing new it waits for the publication to store another pitch, so it never
/// polls on a timer and stalls only if that publication does.
pub struct Discoveries {
    parameters: Parameters,
    reader: DropspotReader,
    group_key: Zeroizing<[u8; 32]>,
    publication: Observed<PublicationState>,
    /// The id of the publication that drives the sweeps.
    publication_id: [u8; 32],
    observer: Observer,
    /// Every pitch opened, once each.
    opened: Vec<Pitch>,
    /// The publication, round and index of each pitch in `opened`.
    known: HashSet<([u8; 32], u64, u16)>,
    /// Windows observed and not yet handed out, oldest first.
    pending: VecDeque<Discovery>,
    /// For the watchdog's report.
    sweeps: Arc<Mutex<Sweeps>>,
}

/// What the sweeps of a `Discoveries` have seen so far.
#[derive(Debug, Default)]
struct Sweeps {
    /// Sweeps begun.
    sweeps: u64,
    reads: u64,
    failed_reads: u64,
    /// Why the last failed read failed.
    last_failure: Option<String>,
    /// Pitches opened, once each.
    opened: u64,
    /// Windows observed.
    observed: u64,
    /// The length of `Discoveries::pending`, as of the last look.
    pending: usize,
}

impl Discoveries {
    /// Discovers windows under `key` in the Dropspots of `manifest`, driven by `publication`.
    pub fn new(manifest: &Manifest, key: &PortalKey, publication: &Publication) -> Self {
        let parameters = Parameters::of(manifest);
        Self {
            parameters,
            reader: DropspotReader::new(manifest),
            group_key: Zeroizing::new(*key.group_key()),
            publication: publication.state(),
            publication_id: *publication.id(),
            observer: Observer::new(parameters),
            opened: Vec::new(),
            known: HashSet::new(),
            pending: VecDeque::new(),
            sweeps: Arc::default(),
        }
    }

    /// A knock for `discovery` with a fresh tunnel key: the key, the knock key, and the
    /// datagram.
    pub fn knock(&self, discovery: &Discovery) -> (TunnelKey, KnockKey, [u8; 64]) {
        let protocol = &self.parameters.protocol;
        let tunnel_key = TunnelKey::generate(protocol.pin).unwrap();
        let knock_key = KnockKey::new(&discovery.key, protocol);
        let datagram = knock_key.knock(tunnel_key.pin());
        (tunnel_key, knock_key, datagram)
    }

    /// The next window observed, oldest first.
    pub async fn next(&mut self, dog: &Dog) -> Discovery {
        self.sweep_until(dog, "a window observed", |this| this.pending.pop_front())
            .await
    }

    /// The first window of this publication, observed by a sweep that starts after the call,
    /// whose last round comes after the first round the publication emits after the call. Its
    /// publication was active after the call and its knock lifetime runs from its last round,
    /// so it is live; and no earlier call handed it out, so it has answered no knock from this
    /// side.
    pub async fn fresh(&mut self, dog: &Dog) -> Discovery {
        let called = self.publication.now().writes.rounds;
        let since = dog
            .reach(
                "a round emitted after the call, to date a fresh window by",
                &mut self.publication,
                |state| state.writes.rounds > called,
            )
            .await
            .last_round
            .expect("a round's number is published with it");
        // Windows observed before here are not fresh.
        let from = self.pending.len();
        self.sweep_until(dog, "a fresh window observed", |this| {
            let index = (from..this.pending.len())
                .find(|&index| this.ends_after(&this.pending[index], since))?;
            this.pending.remove(index)
        })
        .await
    }

    /// Sweeps until `reached` holds of every pitch opened so far.
    pub async fn opened_until(
        &mut self,
        dog: &Dog,
        what: &str,
        mut reached: impl FnMut(&[Pitch]) -> bool,
    ) {
        self.sweep_until(dog, what, |this| reached(&this.opened).then_some(()))
            .await;
    }

    /// The first `found`: checked before any sweep and after each one. The watchdog's report
    /// shows what the sweeps have seen.
    async fn sweep_until<T>(
        &mut self,
        dog: &Dog,
        what: &str,
        mut found: impl FnMut(&mut Self) -> Option<T>,
    ) -> T {
        let sweeps = self.sweeps.clone();
        let describe = move || format!("{:?}", lock(&sweeps));
        dog.event_showing(&format!("{what}, by sweeps"), describe, async {
            loop {
                if let Some(found) = self.find(&mut found) {
                    return found;
                }
                let seen = self.publication.now().writes.stored;
                self.sweep(dog, what).await;
                if let Some(found) = self.find(&mut found) {
                    return found;
                }
                dog.reach(
                    &format!("{what}: a pitch stored after the last sweep began"),
                    &mut self.publication,
                    |state| state.writes.stored > seen,
                )
                .await;
            }
        })
        .await
    }

    /// `found`, recording the windows it leaves pending.
    fn find<T>(&mut self, found: &mut impl FnMut(&mut Self) -> Option<T>) -> Option<T> {
        let found = found(self);
        lock(&self.sweeps).pending = self.pending.len();
        found
    }

    /// Reads every Dropspot once, appending each new pitch that opens to `opened` and each
    /// window it completes to `pending`. A read that fails is recorded and skipped.
    async fn sweep(&mut self, dog: &Dog, what: &str) {
        let parameters = self.parameters;
        lock(&self.sweeps).sweeps += 1;
        for y in 0..parameters.dropspot_count as u16 {
            let read = dog
                .event(
                    &format!("{what}: a sweep's read of Dropspot {y}"),
                    self.reader.read(y),
                )
                .await;
            let blob = match read {
                Ok(blob) => {
                    lock(&self.sweeps).reads += 1;
                    blob
                }
                Err(error) => {
                    let mut sweeps = lock(&self.sweeps);
                    sweeps.failed_reads += 1;
                    sweeps.last_failure = Some(format!("Dropspot {y}: {error}"));
                    continue;
                }
            };
            for slot in blob.chunks(parameters.slot_size_bytes) {
                let Ok(pitch) = pitch::open(&self.group_key, y, slot, &parameters) else {
                    continue;
                };
                // One pitch per round and index, read again until it is replaced.
                if !self
                    .known
                    .insert((pitch.data.publication_id, pitch.data.r, pitch.y))
                {
                    continue;
                }
                self.opened.push(pitch);
                let entry = self.opened.last().expect("just appended");
                let observed = self.observer.observe(entry, &self.opened);
                let mut sweeps = lock(&self.sweeps);
                sweeps.opened += 1;
                sweeps.observed += observed.len() as u64;
                self.pending.extend(observed);
            }
        }
    }

    /// Whether `window` is this publication's and its last round comes after round `since`.
    fn ends_after(&self, window: &Discovery, since: u64) -> bool {
        window.publication_id == self.publication_id && window.w > since
    }
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends `datagram` to `address` from a fresh loopback socket, and returns the socket.
pub async fn send(address: SocketAddr, datagram: &[u8]) -> UdpSocket {
    let socket = UdpSocket::bind(loopback()).await.unwrap();
    socket.send_to(datagram, address).await.unwrap();
    socket
}

/// The next datagram `socket` receives, and where it came from: only where a reply is expected.
pub async fn reply(dog: &Dog, what: &str, socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut buffer = [0; 2048];
    let (length, from) = dog
        .event(what, socket.recv_from(&mut buffer))
        .await
        .unwrap();
    (buffer[..length].to_vec(), from)
}

/// Shows that `socket` got no reply to anything it sent before: a valid knock for a fresh window
/// goes from `socket` to the pitcher at `address`, and the first datagram back must be its reply.
/// One socket's datagrams to one address are read, judged, and answered in order, and the replies
/// leave one pitcher socket for one destination, so a reply to anything earlier would arrive
/// first. Returns the knock's tunnel key and the pitcher's pin from the reply.
pub async fn fence(
    dog: &Dog,
    socket: &UdpSocket,
    address: SocketAddr,
    discoveries: &mut Discoveries,
) -> (TunnelKey, Pin) {
    let window = discoveries.fresh(dog).await;
    let (tunnel_key, knock_key, datagram) = discoveries.knock(&window);
    socket.send_to(&datagram, address).await.unwrap();
    let (first, from) = reply(dog, "the reply to the fence's knock", socket).await;
    let pin = knock_key
        .open_reply(tunnel_key.pin(), &first)
        .unwrap_or_else(|| {
            panic!(
                "the first datagram back ({} bytes from {from}) is not the reply to the fence's \
                 knock, so something sent before the fence was answered",
                first.len()
            )
        });
    (tunnel_key, pin)
}

/// One HTTP/3 request to a Dropspot at `target`, as any caller could send it: the status and
/// the body.
pub async fn request(
    target: SocketAddr,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
) -> (http::StatusCode, Vec<u8>) {
    let endpoint = quinn::Endpoint::client(loopback()).unwrap();
    let connection = endpoint
        .connect_with(
            dropspot_client(Duration::from_secs(5)),
            target,
            &target.ip().to_string(),
        )
        .unwrap()
        .await
        .unwrap();
    let (mut driver, mut sender) = h3::client::new(h3_quinn::Connection::new(connection.clone()))
        .await
        .unwrap();
    let drive = tokio::spawn(async move {
        let _ = std::future::poll_fn(|context| driver.poll_close(context)).await;
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{target}{path}"))
        .body(())
        .unwrap();
    let mut stream = sender.send_request(request).await.unwrap();
    // The Dropspot may answer early and stop the request side.
    if let Some(body) = body {
        let _ = stream.send_data(Bytes::from(body)).await;
    }
    let _ = stream.finish().await;
    let response = stream.recv_response().await.unwrap();
    let body = read_body(&mut stream).await;
    drive.abort();
    connection.close(0u32.into(), b"");
    (response.status(), body)
}

/// Every byte of a request or response body.
pub async fn read_body<S: h3::quic::RecvStream>(
    stream: &mut h3::client::RequestStream<S, Bytes>,
) -> Vec<u8> {
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await.unwrap() {
        body.put(chunk);
    }
    body
}

/// Serves every request on `tunnel` with its path and body, until the catcher is done.
pub async fn echo(mut tunnel: PitcherTunnel) -> PitcherTunnel {
    while let Ok(Some((request, mut stream))) = tunnel.next_request().await {
        let mut body = Vec::new();
        while let Some(chunk) = stream.recv_data().await.unwrap() {
            body.put(chunk);
        }
        stream
            .send_response(http::Response::builder().status(200).body(()).unwrap())
            .await
            .unwrap();
        let reply = [request.uri().path().as_bytes(), b" ", &body].concat();
        stream.send_data(Bytes::from(reply)).await.unwrap();
        stream.finish().await.unwrap();
    }
    tunnel
}

/// Sends `message` through `tunnel` and returns the reply's body.
pub async fn exchange(tunnel: &CatcherTunnel, message: &str) -> Vec<u8> {
    let mut sender = tunnel.sender();
    let request = http::Request::builder()
        .method("POST")
        .uri("https://portal/echo")
        .body(())
        .unwrap();
    let mut stream = sender.send_request(request).await.unwrap();
    stream
        .send_data(Bytes::from(message.to_owned()))
        .await
        .unwrap();
    stream.finish().await.unwrap();
    assert_eq!(stream.recv_response().await.unwrap().status(), 200);
    read_body(&mut stream).await
}
