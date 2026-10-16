//! A community deployed on loopback for tests: Dropspots at 127.0.0.2 and up, all on one port,
//! and identical copies of one group's `PortalKey`.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use portal::{
    CatcherTunnel, DropspotReader, GROUP_SECRET_BYTES, PitcherTunnel, Portal, PortalKey,
    bytes::{Buf, Bytes},
    core::{
        knock::KnockKey,
        observe::{Discovery, Observer},
        parameters::Parameters,
        pitch,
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
            knock_lifetime_ms: 5_000,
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

/// How long a test waits for a rendezvous before it fails.
pub const RENDEZVOUS: Duration = Duration::from_secs(60);

/// Reads every Dropspot of `manifest` in turn, opening what it can under `key`, until a window
/// is observed: a catcher's discovery, done by hand.
pub async fn discover(manifest: &Manifest, key: &PortalKey) -> Discovery {
    let parameters = Parameters::of(manifest);
    let reader = DropspotReader::new(manifest);
    let mut observer = Observer::new(parameters);
    let mut opened = Vec::new();
    let deadline = tokio::time::Instant::now() + RENDEZVOUS;
    loop {
        assert!(tokio::time::Instant::now() < deadline, "no window observed");
        for y in 0..parameters.dropspot_count as u16 {
            let Ok(blob) = reader.read(y).await else {
                continue;
            };
            for slot in blob.chunks(parameters.slot_size_bytes) {
                if let Ok(pitch) = pitch::open(key.group_key(), y, slot, &parameters) {
                    opened.push(pitch);
                    let entry = opened.last().unwrap();
                    if let Some(discovery) = observer.observe(entry, &opened).into_iter().next() {
                        return discovery;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Sends `datagram` from a fresh socket to `address` and returns the socket with the first
/// datagram that comes back within `wait`.
pub async fn send_and_listen(
    address: SocketAddr,
    datagram: &[u8],
    wait: Duration,
) -> (UdpSocket, Option<Vec<u8>>) {
    let socket = UdpSocket::bind(loopback()).await.unwrap();
    socket.send_to(datagram, address).await.unwrap();
    let mut buffer = [0; 2048];
    let reply = tokio::time::timeout(wait, socket.recv_from(&mut buffer))
        .await
        .ok()
        .map(|received| buffer[..received.unwrap().0].to_vec());
    (socket, reply)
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
