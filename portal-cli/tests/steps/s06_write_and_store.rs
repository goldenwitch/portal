//! Step 6: Write and store

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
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

use crate::support::{
    network::{loopback, portals, request, settings, silent},
    watchdog::{WATCHDOG, watched},
};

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
    watched(
        "a_write_replaces_one_slot_chosen_at_random_without_saying_which",
        |dog| async move {
            let dropspot = Dropspot::serve(loopback(), small()).unwrap();
            let target = dropspot.local_addr().unwrap();
            let mut chosen = [0u32; 8];
            for round in 0..160u32 {
                let before = dropspot.slots().snapshot();
                let body = vec![(round % 251) as u8; SLOT];
                let (status, reply) = dog
                    .event(
                        &format!("write {round}"),
                        request(target, "POST", "/dropspot/write", Some(body.clone())),
                    )
                    .await;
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
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropspot_answers_only_its_two_operations() {
    watched(
        "a_dropspot_answers_only_its_two_operations",
        |dog| async move {
            let dropspot = Dropspot::serve(loopback(), small()).unwrap();
            let target = dropspot.local_addr().unwrap();
            let before = dropspot.slots().snapshot();

            for (body, status) in [
                (vec![1; SLOT - 1], StatusCode::BAD_REQUEST),
                (vec![], StatusCode::BAD_REQUEST),
                (vec![1; SLOT + 1], StatusCode::PAYLOAD_TOO_LARGE),
            ] {
                let length = body.len();
                let (answered, _) = dog
                    .event(
                        &format!("a write of {length} bytes"),
                        request(target, "POST", "/dropspot/write", Some(body)),
                    )
                    .await;
                assert_eq!(answered, status, "{length} bytes");
            }
            for (method, path) in [
                ("GET", "/dropspot/write"),
                ("POST", "/dropspot/read"),
                ("PUT", "/dropspot/write"),
                ("GET", "/"),
                ("DELETE", "/dropspot/read"),
            ] {
                let (status, body) = dog
                    .event(
                        &format!("{method} {path}"),
                        request(target, method, path, None),
                    )
                    .await;
                assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
                assert!(body.is_empty());
            }
            assert_eq!(dropspot.slots().snapshot(), before);
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_slot_starts_as_random_bytes() {
    watched("every_slot_starts_as_random_bytes", |dog| async move {
        let first = Dropspot::serve(loopback(), small()).unwrap();
        let second = Dropspot::serve(loopback(), small()).unwrap();
        let (status, snapshot) = dog
            .event(
                "a read of the first Dropspot",
                request(first.local_addr().unwrap(), "GET", "/dropspot/read", None),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(snapshot.len(), 8 * SLOT);
        assert_ne!(snapshot, second.slots().snapshot());
        let zeros = snapshot.iter().filter(|byte| **byte == 0).count();
        assert!(zeros < snapshot.len() / 100, "{zeros} zero bytes");
    })
    .await;
}

/// An HTTP/3 server that records the header fields of each request it receives.
fn recorder() -> (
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
    watched(
        "a_write_carries_only_the_pseudo_header_fields",
        |dog| async move {
            let (address, recorded, task) = recorder();
            let mut listed = settings(1, address.port());
            listed.dropspots[0].host = portal::manifest::Host::Ipv4([127, 0, 0, 1].into());
            let manifest = Manifest::new(listed).unwrap();

            let writer = DropspotWriter::new(&manifest);
            let status = dog
                .event(
                    "a write to the recorder",
                    writer.write(0, Bytes::from(vec![0; SLOT])),
                )
                .await
                .unwrap();
            assert_eq!(status, StatusCode::NO_CONTENT);
            let recorded = recorded.lock().unwrap().clone();
            assert_eq!(recorded.len(), 1);
            assert!(recorded[0].is_empty(), "{:?}", recorded[0]);
            task.abort();
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_waits_for_a_dropspot_to_accept_a_pitch() {
    watched(
        "nothing_waits_for_a_dropspot_to_accept_a_pitch",
        |dog| async move {
            // Neither Dropspot ever answers, and a write's deadline lies past the watchdog, so
            // no write can have an outcome while this test runs.
            let past_the_watchdog = u64::try_from((WATCHDOG * 2).as_millis()).unwrap();
            let manifest = silent(2, |settings| {
                settings.community.request_deadline_ms = past_the_watchdog
            });
            let [portal] = portals(&manifest, 1).try_into().unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let mut state = publication.state();
            dog.show("the publication", &state);
            let writes = dog
                .reach("six rounds emitted", &mut state, |state| {
                    state.writes.rounds >= 6
                })
                .await
                .writes;
            // Six rounds went out, each launching both its writes, while every write was still
            // pending: no round waited on one.
            assert_eq!(writes.settled(), 0, "{writes:?}");
            assert_eq!(writes.launched, 2 * writes.rounds, "{writes:?}");
            assert_eq!(writes.unwritten_rounds, 0, "{writes:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_pitch_is_written_once_with_exactly_one_outcome() {
    watched(
        "each_pitch_is_written_once_with_exactly_one_outcome",
        |dog| async move {
            // Neither Dropspot ever answers, so every write fails at its deadline, three round
            // periods after it is launched.
            let manifest = silent(2, |settings| settings.community.request_deadline_ms = 300);
            let [portal] = portals(&manifest, 1).try_into().unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let mut state = publication.state();
            dog.show("the publication", &state);
            let first = dog
                .reach("two rounds emitted", &mut state, |state| {
                    state.writes.rounds >= 2
                })
                .await
                .writes;
            // The publication's own rounds, on the portal clock, measure the deadline, which runs
            // on the runtime's timer: the writes of the first rounds fail well before fifteen
            // more round periods pass.
            let bound = first.rounds + 15;
            let failed = dog
                .reach(
                    "the first rounds' writes failed, or fifteen more rounds",
                    &mut state,
                    |state| state.writes.failed >= first.launched || state.writes.rounds >= bound,
                )
                .await;
            assert!(
                failed.writes.failed >= first.launched,
                "the first rounds' writes outlasted fifteen round periods: {first:?}, then \
                 {failed:?}"
            );
            publication.retire();
            let writes = dog
                .settled("every launched write's outcome", &mut state)
                .await
                .writes;
            // Each pitch was launched once, with its round, and had exactly one outcome: an
            // error, which is telemetry only. Nothing was stored or refused.
            assert_eq!(writes.launched, 2 * writes.rounds, "{writes:?}");
            assert_eq!(writes.failed, writes.launched, "{writes:?}");
            assert_eq!((writes.stored, writes.refused), (0, 0), "{writes:?}");
        },
    )
    .await;
}
