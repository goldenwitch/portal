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
async fn a_severed_pipe_finds_its_peer_again_and_loses_nothing() {
    let community = deploy(4, |_| {});
    let [writer, reader] = portals(&community.manifest, 2).try_into().unwrap();
    let writing = writer.connect(&[loopback()], vec![]).unwrap();
    let mut reading = reader.connect(&[loopback()], vec![]).unwrap();

    let sent = pattern(5, 3_000_000);
    let write = {
        let sent = sent.clone();
        tokio::spawn(async move {
            let mut writing = writing;
            for (index, chunk) in sent.chunks(100_000).enumerate() {
                writing.write_all(chunk).await.unwrap();
                if index == 10 {
                    // The pipe buffers this much before any peer is found; once a tunnel
                    // carries it, every tunnel closes mid-stream, as a lost path would close it.
                    while !(writing.telemetry().paired && writing.telemetry().live > 0) {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    writing.sever_tunnels();
                }
            }
            writing.shutdown().await.unwrap();
            writing.close().await.unwrap();
        })
    };
    let mut received = Vec::new();
    tokio::time::timeout(RENDEZVOUS, reading.read_to_end(&mut received))
        .await
        .expect("the pipe ended")
        .unwrap();
    assert!(
        received == sent,
        "{} of {} bytes, in order",
        received.len(),
        sent.len()
    );
    write.await.unwrap();
    assert!(
        reading.telemetry().tunnels >= 2,
        "{:?}",
        reading.telemetry()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_vanishes_breaks_the_pipe() {
    let community = deploy(4, |_| {});
    let [staying, leaving] = portals(&community.manifest, 2).try_into().unwrap();
    let mut staying = staying.connect(&[loopback()], vec![]).unwrap();
    let mut gone = leaving.connect(&[loopback()], vec![]).unwrap();
    gone.write_all(b"first").await.unwrap();
    let mut buffer = [0; 5];
    tokio::time::timeout(RENDEZVOUS, staying.read_exact(&mut buffer))
        .await
        .expect("the portals met")
        .unwrap();

    // The peer vanishes without ending its side; a pair is for life, so the pipe breaks once
    // idle_timeout_seconds pass without it.
    gone.abort();
    leaving.retire();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(RENDEZVOUS, staying.read_to_end(&mut rest))
        .await
        .expect("the pipe broke");
    assert_eq!(
        read.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionAborted
    );
    assert!(staying.write_all(b"more").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipe_closed_before_any_peer_still_delivers() {
    let community = deploy(4, |_| {});
    let [early, late] = portals(&community.manifest, 2).try_into().unwrap();
    let mut early = early.connect(&[loopback()], vec![]).unwrap();
    early
        .write_all(b"written before anyone came")
        .await
        .unwrap();
    let closing = tokio::spawn(early.close());

    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut late = late.connect(&[loopback()], vec![]).unwrap();
    late.shutdown().await.unwrap();
    let mut received = Vec::new();
    let read = tokio::time::timeout(RENDEZVOUS, late.read_to_end(&mut received)).await;
    assert!(read.is_ok(), "no end: {:?}", late.telemetry());
    read.unwrap().unwrap();
    assert_eq!(received, b"written before anyone came");
    closing.await.unwrap().expect("every byte was delivered");
    late.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn three_members_pair_two_and_never_mix_bytes() {
    let community = deploy(4, |_| {});
    let connections: Vec<_> = portals(&community.manifest, 3)
        .into_iter()
        .map(|portal| portal.connect(&[loopback()], vec![]).unwrap())
        .collect();
    let mut exchanges = tokio::task::JoinSet::new();
    for (index, connection) in connections.into_iter().enumerate() {
        exchanges.spawn(async move {
            let message = pattern(index as u8 * 50, 100_000);
            (index, exchange(connection, message).await)
        });
    }
    // Two pair and finish; the third has no one left to pair with.
    let mut finished = Vec::new();
    while finished.len() < 2 {
        let (index, received) = tokio::time::timeout(RENDEZVOUS, exchanges.join_next())
            .await
            .expect("a pair finished")
            .unwrap()
            .unwrap();
        finished.push((index, received));
    }
    let [(first, at_first), (second, at_second)] = <[_; 2]>::try_from(finished).unwrap();
    assert!(
        at_first == pattern(second as u8 * 50, 100_000),
        "{first} read {second}'s bytes"
    );
    assert!(
        at_second == pattern(first as u8 * 50, 100_000),
        "{second} read {first}'s bytes"
    );
    exchanges.abort_all();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_portal_breaks_a_pipe_without_a_tunnel() {
    let community = deploy(2, |_| {});
    let [portal] = portals(&community.manifest, 1).try_into().unwrap();
    let mut connection = portal.connect(&[loopback()], vec![]).unwrap();
    portal.retire();
    let mut received = Vec::new();
    let read = tokio::time::timeout(
        Duration::from_secs(5),
        connection.read_to_end(&mut received),
    )
    .await
    .expect("the pipe broke at once");
    assert_eq!(
        read.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionAborted
    );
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
    reading.close().await.unwrap();
}
