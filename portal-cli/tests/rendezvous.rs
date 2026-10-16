//! Open portals of one group find each other through a deployed community and carry bytes,
//! whichever tunnels form between them.

mod support;

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use support::network::{RENDEZVOUS, deploy, loopback, portals};

/// Writes `message`, ends this side, and returns everything the other side wrote.
async fn exchange(mut connection: portal::Connection, message: Vec<u8>) -> Vec<u8> {
    let (mut reader, mut writer) = tokio::io::split(&mut connection);
    let write = async {
        writer.write_all(&message).await.unwrap();
        writer.shutdown().await.unwrap();
    };
    let read = async {
        let mut received = Vec::new();
        reader.read_to_end(&mut received).await.unwrap();
        received
    };
    let ((), received) = tokio::join!(write, read);
    received
}

fn pattern(seed: u8, length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_open_portals_carry_bytes_both_ways() {
    let community = deploy(4, |_| {});
    let [first, second] = portals(&community.manifest, 2).try_into().unwrap();
    let first = first.connect(&[loopback()], vec![]).unwrap();
    let second = second.connect(&[loopback()], vec![]).unwrap();

    // Enough bytes to cross many HTTP/3 frames and fill the pipes both ways at once.
    let (from_first, from_second) = (pattern(1, 300_000), pattern(2, 200_000));
    let (at_second, at_first) = tokio::time::timeout(RENDEZVOUS, async {
        tokio::join!(
            exchange(second, from_second.clone()),
            exchange(first, from_first.clone())
        )
    })
    .await
    .expect("the portals met");
    assert!(at_first == from_second, "the first portal read other bytes");
    assert!(
        at_second == from_first,
        "the second portal read other bytes"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lone_portal_never_knocks_itself() {
    let community = deploy(4, |_| {});
    let [portal] = portals(&community.manifest, 1).try_into().unwrap();
    let connection = portal.connect(&[loopback()], vec![]).unwrap();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let telemetry = connection.telemetry();
    assert!(telemetry.catch.own > 0, "{telemetry:?}");
    assert_eq!(telemetry.catch.knocks, 0, "{telemetry:?}");
    assert_eq!(telemetry.pitch.datagrams, 0, "{telemetry:?}");
    assert_eq!(telemetry.tunnels, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_portal_finds_another_peer_after_its_tunnels_close() {
    let community = deploy(4, |_| {});
    let [staying, leaving, arriving] = portals(&community.manifest, 3).try_into().unwrap();
    let mut staying = staying.connect(&[loopback()], vec![]).unwrap();

    let mut gone = leaving.connect(&[loopback()], vec![]).unwrap();
    gone.write_all(b"first ").await.unwrap();
    let mut buffer = [0; 6];
    tokio::time::timeout(RENDEZVOUS, staying.read_exact(&mut buffer))
        .await
        .expect("the first peer arrived")
        .unwrap();
    assert_eq!(&buffer, b"first ");
    // The first peer vanishes without ending its side: its tunnels close under the other.
    gone.abort();
    leaving.retire();

    let mut next = arriving.connect(&[loopback()], vec![]).unwrap();
    next.write_all(b"second").await.unwrap();
    next.shutdown().await.unwrap();
    let mut rest = Vec::new();
    tokio::time::timeout(RENDEZVOUS, staying.read_to_end(&mut rest))
        .await
        .expect("the next peer arrived and finished")
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&rest), "second");
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_written_before_a_drop_are_still_delivered() {
    let community = deploy(4, |_| {});
    let [writer, reader] = portals(&community.manifest, 2).try_into().unwrap();
    let mut writing = writer.connect(&[loopback()], vec![]).unwrap();
    let mut reading = reader.connect(&[loopback()], vec![]).unwrap();

    writing.write_all(b"x").await.unwrap();
    let mut first = [0; 1];
    tokio::time::timeout(RENDEZVOUS, reading.read_exact(&mut first))
        .await
        .expect("the portals met")
        .unwrap();
    // Written, then dropped at once: the bytes are still in flight.
    let rest = pattern(3, 400_000);
    writing.write_all(&rest).await.unwrap();
    drop(writing);

    let mut received = Vec::new();
    tokio::time::timeout(RENDEZVOUS, reading.read_to_end(&mut received))
        .await
        .expect("the pipe ended")
        .unwrap();
    assert!(
        received == rest,
        "{} of {} bytes",
        received.len(),
        rest.len()
    );
    reading.close().await;
}
