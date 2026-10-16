//! A community deployed on loopback for tests: Dropspots at 127.0.0.2 and up, all on one port,
//! and identical copies of one group's `PortalKey`.

use std::{
    collections::{HashSet, VecDeque},
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use portal::{
    CatcherTunnel, DropspotReader, GROUP_SECRET_BYTES, Observed, PitcherTunnel, Portal, PortalKey,
    Publication, PublicationState,
    bytes::{Buf, Bytes},
    core::{
        knock::KnockKey,
        observe::{Discovery, Observer},
        parameters::Parameters,
        pitch::{self, Pitch},
    },
    h3, h3_quinn, http,
    manifest::{
        Community, Dropspot as Listed, Host, Lifecycle, Manifest, ManifestSettings, Quorum, Version,
    },
    quinn,
    transport::TunnelKey,
};
use portal_dropspot::{Dropspot, Settings};
use tokio::net::UdpSocket;
use zeroize::Zeroizing;

use super::watchdog::{Dog, WATCHDOG};

/// A small, fast community: 4 Dropspots of 8 slots of 4096 bytes, 100 ms rounds, and windows
/// of 3 rounds that need 2 Dropspots and 2 rounds.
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
        lifecycle: Lifecycle::from_ordered([600, 10, 10, 4]),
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

/// Serves `count` Dropspots on one free port and mints the community that lists them, after
/// `adjust` changes its settings.
pub fn deploy(count: usize, adjust: impl Fn(&mut ManifestSettings)) -> Deployed {
    for _ in 0..20 {
        let mut probe = settings(count, 0);
        adjust(&mut probe);
        let manifest_for_settings = Manifest::new(settings_with_port(&probe, 1)).unwrap();
        let dropspot_settings = Settings::of(&manifest_for_settings);
        let first = Dropspot::serve(
            SocketAddr::from((dropspot_ip(0), 0)),
            dropspot_settings.clone(),
        )
        .expect("a loopback Dropspot binds");
        let port = first.local_addr().unwrap().port();
        let mut dropspots = vec![first];
        for index in 1..count {
            match Dropspot::serve(
                SocketAddr::from((dropspot_ip(index), port)),
                dropspot_settings.clone(),
            ) {
                Ok(dropspot) => dropspots.push(dropspot),
                Err(_) => break,
            }
        }
        if dropspots.len() == count {
            let manifest = Manifest::new(settings_with_port(&probe, port)).unwrap();
            return Deployed {
                manifest,
                dropspots,
            };
        }
    }
    panic!("no port was free on every loopback Dropspot address");
}

fn settings_with_port(settings: &ManifestSettings, port: u16) -> ManifestSettings {
    let mut settings = settings.clone();
    settings.community.well_known_port = port;
    settings
}

/// One group's `PortalKey` in `copies` identical copies.
pub fn group(manifest: &Manifest, label: &str, copies: usize) -> Vec<PortalKey> {
    let mut secret = [0; GROUP_SECRET_BYTES];
    getrandom::fill(&mut secret).unwrap();
    let key = PortalKey::from_secret(manifest.clone(), label.to_owned(), &mut secret).unwrap();
    let file = key.to_file().unwrap();
    (0..copies)
        .map(|_| PortalKey::from_file(&file).unwrap())
        .collect()
}

/// Identical copies of one group's key, each opened as a runtime Portal.
pub fn portals(manifest: &Manifest, copies: usize) -> Vec<Arc<Portal>> {
    group(manifest, "test-group", copies)
        .into_iter()
        .map(|key| Portal::from_key(key).unwrap())
        .collect()
}

pub fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// A community whose `count` Dropspots never answer: a UDP socket is bound at each of their
/// addresses, all on one port, after `adjust` changes its settings. The sockets are never read
/// and stay bound until the test process exits, so a request to one gets no packet back, not even
/// an ICMP port unreachable.
pub fn silent(count: usize, adjust: impl Fn(&mut ManifestSettings)) -> Manifest {
    for _ in 0..20 {
        let first = std::net::UdpSocket::bind(SocketAddr::from((dropspot_ip(0), 0)))
            .expect("a loopback socket binds");
        let port = first.local_addr().unwrap().port();
        let mut sockets = vec![first];
        for index in 1..count {
            match std::net::UdpSocket::bind(SocketAddr::from((dropspot_ip(index), port))) {
                Ok(socket) => sockets.push(socket),
                Err(_) => break,
            }
        }
        if sockets.len() == count {
            let mut probe = settings(count, port);
            adjust(&mut probe);
            sockets.leak();
            return Manifest::new(settings_with_port(&probe, port)).unwrap();
        }
    }
    panic!("no port was free on every loopback Dropspot address");
}

/// A catcher's discovery done by hand, driven by one publication's progress: each sweep reads
/// every Dropspot, opens what it can under the group key, and observes each new pitch. When a
/// sweep turns up nothing new it waits for the publication to store another pitch, so it never
/// polls on a timer and stalls only if that publication does.
pub struct Discoveries {
    parameters: Parameters,
    reader: DropspotReader,
    group_key: Zeroizing<[u8; 32]>,
    publication: Observed<PublicationState>,
    observer: Observer,
    /// Every pitch opened, once each.
    opened: Vec<Pitch>,
    /// The publication, round and index of each pitch in `opened`.
    known: HashSet<([u8; 32], u64, u16)>,
    /// Windows observed and not yet handed out, oldest first.
    pending: VecDeque<Discovery>,
    /// What the sweeps have seen, for the watchdog's report.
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
    /// Windows observed and not yet handed out, as of the last look.
    pending: usize,
}

impl Discoveries {
    /// Discovers windows under `key` in the Dropspots of `manifest`, waiting on `publication`
    /// whenever a sweep turns up nothing new.
    pub fn new(manifest: &Manifest, key: &PortalKey, publication: &Publication) -> Self {
        let parameters = Parameters::of(manifest);
        Self {
            parameters,
            reader: DropspotReader::new(manifest),
            group_key: Zeroizing::new(*key.group_key()),
            publication: publication.state(),
            observer: Observer::new(parameters),
            opened: Vec::new(),
            known: HashSet::new(),
            pending: VecDeque::new(),
            sweeps: Arc::default(),
        }
    }

    /// The next window observed, oldest first.
    pub async fn next(&mut self, dog: &Dog) -> Discovery {
        self.next_where(dog, |_| true).await
    }

    /// The next window observed for which `keep` holds. The others stay for later calls.
    pub async fn next_where(
        &mut self,
        dog: &Dog,
        mut keep: impl FnMut(&Discovery) -> bool,
    ) -> Discovery {
        self.sweep_until(dog, "a window observed", |this| {
            let index = this.pending.iter().position(&mut keep)?;
            this.pending.remove(index)
        })
        .await
    }

    /// The first window, observed by a sweep that starts after the call, that holds a round
    /// witnessed after the first round this publication emits after the call. Its publication
    /// was active after the call and its knock lifetime runs from then, so it is live; and no
    /// earlier call handed it out, so it has answered no knock from this side.
    pub async fn fresh(&mut self, dog: &Dog) -> Discovery {
        let called = self.publication.now().writes.rounds;
        let since = dog
            .reach(
                "a round emitted after the call, to date a fresh window by",
                &mut self.publication,
                |state| state.writes.rounds > called,
            )
            .await
            .last_witnessed_ms
            .expect("a round's witnessed time is published with it");
        // Windows observed before here are not fresh.
        let from = self.pending.len();
        self.sweep_until(dog, "a fresh window observed", |this| {
            let index = (from..this.pending.len())
                .find(|&index| this.witnessed_after(&this.pending[index], since))?;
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

    /// The first `found`: checked before any sweep and after each one. A sweep that finds
    /// nothing waits for the publication to store a pitch after it began. The watchdog's report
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

    /// Reads every Dropspot once, appending each new pitch that opens to the journal and each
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

    /// Whether a pitch opened for `window` was witnessed after `since`.
    fn witnessed_after(&self, window: &Discovery, since: i64) -> bool {
        self.opened.iter().any(|pitch| {
            pitch.data.publication_id == window.publication_id
                && pitch.data.witnessed_ms > since
                && pitch.data.shares.iter().any(|share| share.w == window.w)
        })
    }
}

fn lock(sweeps: &Mutex<Sweeps>) -> MutexGuard<'_, Sweeps> {
    sweeps.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends `datagram` to `address` from a fresh loopback socket, and returns the socket.
pub async fn send(address: SocketAddr, datagram: &[u8]) -> UdpSocket {
    let socket = UdpSocket::bind(loopback()).await.unwrap();
    socket.send_to(datagram, address).await.unwrap();
    socket
}

/// The next datagram `socket` receives, and where it came from: only where a reply is expected.
pub async fn reply(dog: &Dog, socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    receive(dog, "a reply", socket).await
}

/// Shows that `socket` got no reply to anything it sent before: a valid knock for a fresh window
/// goes from `socket` to the pitcher at `address`, and the first datagram back must be its reply.
/// One socket's datagrams to one address are read, judged, and answered in order, and the replies
/// leave one pitcher socket for one destination, so a reply to anything earlier would arrive
/// first.
pub async fn fence(
    dog: &Dog,
    socket: &UdpSocket,
    address: SocketAddr,
    discoveries: &mut Discoveries,
) {
    let window = discoveries.fresh(dog).await;
    let (tunnel_key, knock_key, datagram) = knock(&window);
    socket.send_to(&datagram, address).await.unwrap();
    let (first, from) = receive(dog, "the reply to the fence's knock", socket).await;
    assert!(
        knock_key.open_reply(tunnel_key.pin(), &first).is_some(),
        "the first datagram back ({} bytes from {from}) is not the reply to the fence's knock, \
         so something sent before the fence was answered",
        first.len()
    );
}

async fn receive(dog: &Dog, what: &str, socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut buffer = [0; 2048];
    let (length, from) = dog
        .event(what, socket.recv_from(&mut buffer))
        .await
        .unwrap();
    (buffer[..length].to_vec(), from)
}

/// A knock for `discovery` with a fresh tunnel key: the key and the datagram.
pub fn knock(discovery: &Discovery) -> (TunnelKey, KnockKey, [u8; 64]) {
    let tunnel_key = TunnelKey::generate().unwrap();
    let knock_key = KnockKey::new(&discovery.key);
    let datagram = knock_key.knock(tunnel_key.pin());
    (tunnel_key, knock_key, datagram)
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
            portal::transport::dropspot_client(Duration::from_secs(5)),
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
    while let Some(mut chunk) = stream.recv_data().await.unwrap() {
        while chunk.has_remaining() {
            let piece = chunk.chunk().to_vec();
            chunk.advance(piece.len());
            body.extend(piece);
        }
    }
    body
}

/// Serves every request on `tunnel` with its path and body, until the catcher is done.
pub async fn echo(mut tunnel: PitcherTunnel) -> PitcherTunnel {
    while let Ok(Some((request, mut stream))) = tunnel.next_request().await {
        let mut body = Vec::new();
        while let Some(mut chunk) = stream.recv_data().await.unwrap() {
            while chunk.has_remaining() {
                let piece = chunk.chunk().to_vec();
                chunk.advance(piece.len());
                body.extend(piece);
            }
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
