//! Step 6: Write and store

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use portal::{
    DropspotWriter,
    bytes::Bytes,
    h3, h3_quinn,
    http::{self, StatusCode},
    manifest::Manifest,
    quinn,
};
use portal_dropspot::{Dropspot, Settings};

use crate::support::network::{deploy, loopback, portals, request, settings};

const SLOT: usize = 4096;

fn small() -> Settings {
    Settings {
        slots_per_dropspot: 8,
        slot_size_bytes: SLOT,
        ..Settings::default()
    }
}

/// The slot indices where two snapshots differ.
fn changed(before: &[u8], after: &[u8]) -> Vec<usize> {
    before
        .chunks(SLOT)
        .zip(after.chunks(SLOT))
        .enumerate()
        .filter(|(_, (left, right))| left != right)
        .map(|(index, _)| index)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_replaces_one_slot_chosen_at_random_without_saying_which() {
    let dropspot = Dropspot::serve(loopback(), small()).unwrap();
    let target = dropspot.local_addr().unwrap();
    let mut chosen = [0u32; 8];
    for round in 0..160u32 {
        let before = dropspot.slots().snapshot();
        let body = vec![(round % 251) as u8; SLOT];
        let (status, reply) = request(target, "POST", "/dropspot/write", Some(body.clone())).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(reply.is_empty());
        let after = dropspot.slots().snapshot();
        let slots = changed(&before, &after);
        if let [slot] = slots[..] {
            assert_eq!(&after[slot * SLOT..(slot + 1) * SLOT], &body[..]);
            chosen[slot] += 1;
        } else {
            // The new body matched what the slot already held.
            assert!(slots.is_empty());
        }
    }
    // 160 uniform choices over 8 slots: each slot is chosen.
    assert!(chosen.iter().all(|count| *count > 0), "{chosen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropspot_answers_only_its_two_operations() {
    let dropspot = Dropspot::serve(loopback(), small()).unwrap();
    let target = dropspot.local_addr().unwrap();
    let before = dropspot.slots().snapshot();

    for (body, status) in [
        (vec![1; SLOT - 1], StatusCode::BAD_REQUEST),
        (vec![], StatusCode::BAD_REQUEST),
        (vec![1; SLOT + 1], StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let length = body.len();
        assert_eq!(
            request(target, "POST", "/dropspot/write", Some(body))
                .await
                .0,
            status,
            "{length} bytes"
        );
    }
    for (method, path) in [
        ("GET", "/dropspot/write"),
        ("POST", "/dropspot/read"),
        ("PUT", "/dropspot/write"),
        ("GET", "/"),
        ("DELETE", "/dropspot/read"),
    ] {
        let (status, body) = request(target, method, path, None).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        assert!(body.is_empty());
    }
    assert_eq!(dropspot.slots().snapshot(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_slot_starts_as_random_bytes() {
    let first = Dropspot::serve(loopback(), small()).unwrap();
    let second = Dropspot::serve(loopback(), small()).unwrap();
    let (status, snapshot) =
        request(first.local_addr().unwrap(), "GET", "/dropspot/read", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(snapshot.len(), 8 * SLOT);
    assert_ne!(snapshot, second.slots().snapshot());
    let zeros = snapshot.iter().filter(|byte| **byte == 0).count();
    assert!(zeros < snapshot.len() / 100, "{zeros} zero bytes");
}

/// An HTTP/3 server that records the header fields of each request it receives.
async fn recorder() -> (
    SocketAddr,
    Arc<Mutex<Vec<http::HeaderMap>>>,
    tokio::task::JoinHandle<()>,
) {
    let endpoint =
        quinn::Endpoint::server(portal::transport::dropspot_server().unwrap(), loopback()).unwrap();
    let address = endpoint.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let headers = recorded.clone();
    let task = tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let connection = incoming.await.unwrap();
            let mut h3 =
                h3::server::Connection::<_, Bytes>::new(h3_quinn::Connection::new(connection))
                    .await
                    .unwrap();
            while let Ok(Some(resolver)) = h3.accept().await {
                let (request, mut stream) = resolver.resolve_request().await.unwrap();
                headers.lock().unwrap().push(request.headers().clone());
                while stream.recv_data().await.unwrap().is_some() {}
                let response = http::Response::builder().status(204).body(()).unwrap();
                stream.send_response(response).await.unwrap();
                stream.finish().await.unwrap();
            }
        }
    });
    (address, recorded, task)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_carries_only_the_pseudo_header_fields() {
    let (address, recorded, task) = recorder().await;
    let mut listed = settings(1, address.port());
    listed.dropspots[0].host = portal::manifest::Host::Ipv4([127, 0, 0, 1].into());
    let manifest = Manifest::new(listed).unwrap();

    let writer = DropspotWriter::new(&manifest);
    let status = writer.write(0, Bytes::from(vec![0; SLOT])).await.unwrap();
    assert_eq!(status, StatusCode::NO_CONTENT);
    let recorded = recorded.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert!(recorded[0].is_empty(), "{:?}", recorded[0]);
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_are_fire_and_forget() {
    // Every Dropspot is unreachable: rounds go on, and each write is telemetry only.
    let community = deploy(2, |settings| settings.community.request_deadline_ms = 300);
    let [portal] = portals(&community.manifest, 1).try_into().unwrap();
    drop(community.dropspots);
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    let telemetry = publication.state().now().writes;
    assert!(telemetry.rounds >= 6, "{telemetry:?}");
    assert_eq!(telemetry.stored, 0);
    assert!(telemetry.failed > 0);
    // Each pitch was written once: no retries.
    assert!(telemetry.failed + telemetry.refused <= telemetry.launched);
}
