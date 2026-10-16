//! Open portals of one group find each other through a deployed community and carry bytes,
//! whichever tunnels form between them. Each test awaits the transitions it needs; the watchdog
//! only reports a stall.

mod support;

use std::{io::ErrorKind, sync::Arc};

use portal::{Connection, ConnectionState, End, Local, Lost, Portal};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use support::{
    network::{deploy, loopback, portals},
    watchdog::{Dog, WATCHDOG, watched},
};

/// Writes `message` and ends this side while reading the peer's bytes to their end, then closes:
/// everything the other side wrote, and the state the pipe settled in. The watchdog shows the
/// pipe as `pipe`.
async fn exchange(
    dog: &Dog,
    pipe: &str,
    mut connection: Connection,
    message: Vec<u8>,
) -> (Vec<u8>, ConnectionState) {
    let mut state = connection.state();
    dog.show(pipe, &state);
    let received = {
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
        let ((), received) = dog
            .event(
                &format!("{pipe}: its bytes written and the peer's read to their end"),
                async { tokio::join!(write, read) },
            )
            .await;
        received
    };
    connection.close();
    let ended = dog.settled(&format!("{pipe} ended"), &mut state).await;
    (received, ended)
}

fn pattern(seed: u8, length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_open_portals_carry_bytes_both_ways() {
    watched("two_open_portals_carry_bytes_both_ways", |dog| async move {
        let community = deploy(4, |_| {});
        let [first, second] = portals(&community.manifest, 2).try_into().unwrap();
        let first = first.connect(&[loopback()], vec![]).unwrap();
        let second = second.connect(&[loopback()], vec![]).unwrap();

        // Enough bytes to cross many HTTP/3 frames and fill the pipes both ways at once.
        let (from_first, from_second) = (pattern(1, 300_000), pattern(2, 200_000));
        let ((at_second, second), (at_first, first)) = tokio::join!(
            exchange(&dog, "the second pipe", second, from_second.clone()),
            exchange(&dog, "the first pipe", first, from_first.clone())
        );
        assert!(at_first == from_second, "the first portal read other bytes");
        assert!(
            at_second == from_first,
            "the second portal read other bytes"
        );
        assert_eq!(first.ended, Some(End::Delivered), "{first:?}");
        assert_eq!(second.ended, Some(End::Delivered), "{second:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lone_portal_never_knocks_itself() {
    watched("a_lone_portal_never_knocks_itself", |dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest, 1).try_into().unwrap();
        let mut connection = portal.connect(&[loopback()], vec![]).unwrap();
        let mut state = connection.state();
        dog.show("the lone pipe", &state);
        // A discovery is counted before it is handed off to be knocked, so a knock of the
        // portal's own window would come only after it. The pipe runs on past several of them,
        // and the counts are read once it has ended.
        dog.reach(
            "three of the portal's own windows discovered",
            &mut state,
            |state| state.catch.own >= 3,
        )
        .await;
        connection.close();
        let ended = dog.settled("the lone pipe ended", &mut state).await;
        // Nothing written, and no one to deliver it to.
        assert_eq!(ended.ended, Some(End::Delivered), "{ended:?}");
        assert_eq!(ended.catch.own, ended.catch.discoveries, "{ended:?}");
        assert_eq!(ended.catch.knocks, 0, "{ended:?}");
        assert_eq!(ended.pitch.datagrams, 0, "{ended:?}");
        assert_eq!(ended.tunnels, 0, "{ended:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_severed_pipe_finds_its_peer_again_and_loses_nothing() {
    watched(
        "a_severed_pipe_finds_its_peer_again_and_loses_nothing",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [writer, reader] = portals(&community.manifest, 2).try_into().unwrap();
            let mut writing = writer.connect(&[loopback()], vec![]).unwrap();
            let mut reading = reader.connect(&[loopback()], vec![]).unwrap();
            let (mut writer_state, mut reader_state) = (writing.state(), reading.state());
            dog.show("the writer's pipe", &writer_state);
            dog.show("the reader's pipe", &reader_state);

            let sent = pattern(5, 3_000_000);
            let write = async {
                let mut severed = 0;
                for (index, chunk) in sent.chunks(100_000).enumerate() {
                    dog.event("the writer's pipe took a chunk", writing.write_all(chunk))
                        .await
                        .unwrap();
                    if index == 10 {
                        // The pipe buffers this much before any peer is found; once a tunnel
                        // carries it, every tunnel closes mid-stream, as a lost path would
                        // close it.
                        severed = dog
                            .event("every established link severed", writing.sever_tunnels())
                            .await;
                        assert!(severed >= 1);
                    }
                }
                dog.event("the writer's end", writing.shutdown())
                    .await
                    .unwrap();
                writing.close();
                (
                    severed,
                    dog.settled("the writer's pipe ended", &mut writer_state)
                        .await,
                )
            };
            let read = async {
                let mut received = Vec::new();
                dog.event(
                    "every byte and the end arrived",
                    reading.read_to_end(&mut received),
                )
                .await
                .unwrap();
                reading.close();
                (
                    received,
                    dog.settled("the reader's pipe ended", &mut reader_state)
                        .await,
                )
            };
            let ((severed, written), (received, read)) = tokio::join!(write, read);
            assert!(
                received == sent,
                "{} of {} bytes, in order",
                received.len(),
                sent.len()
            );
            assert_eq!(written.ended, Some(End::Delivered), "{written:?}");
            assert_eq!(read.ended, Some(End::Delivered), "{read:?}");
            // A link was established again after every established one was severed.
            assert!(written.established > severed, "{written:?}");
            assert!(read.tunnels >= 2, "{read:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_vanishes_breaks_the_pipe() {
    watched("a_peer_that_vanishes_breaks_the_pipe", |dog| async move {
        let community = deploy(4, |_| {});
        let [staying, leaving] = portals(&community.manifest, 2).try_into().unwrap();
        let mut staying = staying.connect(&[loopback()], vec![]).unwrap();
        let mut gone = leaving.connect(&[loopback()], vec![]).unwrap();
        let (mut stays, mut went) = (staying.state(), gone.state());
        dog.show("the staying pipe", &stays);
        dog.show("the vanishing pipe", &went);
        dog.event(
            "the vanishing pipe took the first bytes",
            gone.write_all(b"first"),
        )
        .await
        .unwrap();
        let mut buffer = [0; 5];
        dog.event("the first bytes arrived", staying.read_exact(&mut buffer))
            .await
            .unwrap();

        // The peer vanishes without ending its side; a pair is for life, so the pipe breaks once
        // idle_timeout_seconds pass without it.
        gone.abort();
        leaving.retire();
        let mut rest = Vec::new();
        let read = dog
            .event("the pipe broke", staying.read_to_end(&mut rest))
            .await;
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        let broken = dog.settled("the staying pipe ended", &mut stays).await;
        assert_eq!(broken.ended, Some(End::Broken(Lost::Peer)), "{broken:?}");
        let write = dog
            .event("a write to the broken pipe", staying.write_all(b"more"))
            .await;
        assert_eq!(write.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        let abandoned = dog.settled("the vanished pipe ended", &mut went).await;
        assert_eq!(abandoned.ended, Some(End::Abandoned), "{abandoned:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipe_closed_before_any_peer_still_delivers() {
    const EARLY: &[u8] = b"written before anyone came";
    watched(
        "a_pipe_closed_before_any_peer_still_delivers",
        |dog| async move {
            // A closed pipe's patience runs from its last progress, here the close, so it must
            // outlast finding the peer. It outlasts the watchdog: the early pipe is delivered only
            // once the peer has its bytes and end, and a slow rendezvous stalls on the wait for
            // them, not on an early pipe that gave up.
            let community = deploy(4, |settings| {
                settings.lifecycle.idle_timeout_seconds = 2 * WATCHDOG.as_secs()
            });
            let [early, late] = portals(&community.manifest, 2).try_into().unwrap();
            let mut early = early.connect(&[loopback()], vec![]).unwrap();
            let mut closing = early.state();
            dog.show("the early pipe", &closing);
            dog.event("the early pipe took its bytes", early.write_all(EARLY))
                .await
                .unwrap();
            // Closing is synchronous, so it comes before the late portal exists.
            early.close();
            let closed = dog
                .reach(
                    "the early pipe read every byte and the end",
                    &mut closing,
                    |state| state.local_ended,
                )
                .await;
            assert_eq!(closed.written, EARLY.len() as u64, "{closed:?}");
            assert_eq!(closed.tunnels, 0, "{closed:?}");

            let mut late = late.connect(&[loopback()], vec![]).unwrap();
            let mut lately = late.state();
            dog.show("the late pipe", &lately);
            dog.event("the late pipe's end", late.shutdown())
                .await
                .unwrap();
            let mut received = Vec::new();
            dog.event(
                "the early bytes and their end arrived",
                late.read_to_end(&mut received),
            )
            .await
            .unwrap();
            assert_eq!(received, EARLY);
            late.close();
            let early = dog.settled("the early pipe ended", &mut closing).await;
            assert_eq!(early.ended, Some(End::Delivered), "{early:?}");
            let late = dog.settled("the late pipe ended", &mut lately).await;
            assert_eq!(late.ended, Some(End::Delivered), "{late:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn three_members_pair_two_and_never_mix_bytes() {
    watched(
        "three_members_pair_two_and_never_mix_bytes",
        |dog| async move {
            let community = deploy(4, |_| {});
            let connections: Vec<_> = portals(&community.manifest, 3)
                .into_iter()
                .map(|portal| portal.connect(&[loopback()], vec![]).unwrap())
                .collect();
            let mut exchanges = tokio::task::JoinSet::new();
            for (index, connection) in connections.into_iter().enumerate() {
                let dog = dog.clone();
                exchanges.spawn(async move {
                    let message = pattern(index as u8 * 50, 100_000);
                    let pipe = format!("member {index}'s pipe");
                    (index, exchange(&dog, &pipe, connection, message).await.0)
                });
            }
            // Two pair and finish; the third has no one left to pair with.
            let mut finished = Vec::new();
            while finished.len() < 2 {
                let done = dog.event("a pair finished", exchanges.join_next()).await;
                finished.push(done.unwrap().unwrap());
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
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_portal_breaks_a_pipe_without_a_tunnel() {
    watched(
        "a_retired_portal_breaks_a_pipe_without_a_tunnel",
        |dog| async move {
            let community = deploy(2, |_| {});
            let [portal] = portals(&community.manifest, 1).try_into().unwrap();
            let mut connection = portal.connect(&[loopback()], vec![]).unwrap();
            let mut state = connection.state();
            dog.show("the pipe", &state);
            portal.retire();
            let mut received = Vec::new();
            let read = dog
                .event("the pipe broke", connection.read_to_end(&mut received))
                .await;
            assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
            // Broken by the retirement itself, not by patience running out.
            let broken = dog.settled("the pipe ended", &mut state).await;
            assert_eq!(broken.ended, Some(End::Broken(Lost::Retired)), "{broken:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_aborted_pipe_settles_with_an_outcome_for_every_write() {
    watched(
        "an_aborted_pipe_settles_with_an_outcome_for_every_write",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [portal] = portals(&community.manifest, 1).try_into().unwrap();
            let mut connection = portal.connect(&[loopback()], vec![]).unwrap();
            let mut state = connection.state();
            dog.show("the pipe", &state);
            // Aborted while the first round's writes are in flight.
            dog.reach("the first round's writes launched", &mut state, |state| {
                state.writes.launched >= 1
            })
            .await;
            connection.abort();
            let settled = dog.settled("the aborted pipe ended", &mut state).await;
            assert_eq!(settled.ended, Some(End::Abandoned), "{settled:?}");
            assert_eq!(
                settled.writes.settled(),
                settled.writes.launched,
                "{settled:?}"
            );
        },
    )
    .await;
}

/// Pairs two connections, writes and ends one side's stream, and waits until the other side
/// read it and acknowledged its end. The watchdog shows both pipes.
async fn delivered_one_way(
    dog: &Dog,
    writer: &Arc<Portal>,
    reader: &Arc<Portal>,
    close: bool,
) -> (Connection, Connection) {
    let mut writing = writer.connect(&[loopback()], vec![]).unwrap();
    let mut reading = reader.connect(&[loopback()], vec![]).unwrap();
    let mut written = writing.state();
    dog.show("the writer's pipe", &written);
    dog.show("the reader's pipe", &reading.state());
    dog.event(
        "the writer's pipe took its bytes",
        writing.write_all(b"hello"),
    )
    .await
    .unwrap();
    if close {
        writing.close();
    } else {
        dog.event("the writer's end", writing.shutdown())
            .await
            .unwrap();
    }
    let mut buffer = [0; 5];
    dog.event("the bytes arrived", reading.read_exact(&mut buffer))
        .await
        .unwrap();
    assert_eq!(&buffer, b"hello");
    dog.reach("the writer's end acknowledged", &mut written, |state| {
        state.end_acked
    })
    .await;
    (writing, reading)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_pipe_whose_end_arrived_is_delivered_when_its_portal_retires() {
    watched(
        "a_closed_pipe_whose_end_arrived_is_delivered_when_its_portal_retires",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [writer, reader] = portals(&community.manifest, 2).try_into().unwrap();
            let (writing, mut reading) = delivered_one_way(&dog, &writer, &reader, true).await;
            let mut written = writing.state();
            // The peer vanishes without ending its side, after this side's Portal retired.
            writer.retire();
            reading.abort();
            let settled = dog.settled("the closed pipe ended", &mut written).await;
            assert_eq!(settled.ended, Some(End::Delivered), "{settled:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipe_closed_after_its_peer_is_lost_is_delivered_if_its_end_arrived() {
    watched(
        "a_pipe_closed_after_its_peer_is_lost_is_delivered_if_its_end_arrived",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [writer, reader] = portals(&community.manifest, 2).try_into().unwrap();
            let (mut writing, mut reading) = delivered_one_way(&dog, &writer, &reader, false).await;
            let (mut written, mut read) = (writing.state(), reading.state());
            // The peer vanishes without ending its side. Its Portal retires first, so it neither
            // catches nor answers a knock again. This side then loses every established link,
            // as a lost path would lose it, and its patience to find the peer again runs from
            // the loss. Last, the peer's pipe aborts, closing every tunnel to this side, so one
            // that was still being set up cannot link the two again.
            reader.retire();
            let severed = dog
                .event("every established link severed", writing.sever_tunnels())
                .await;
            assert!(severed >= 1);
            reading.abort();
            dog.settled("the peer's pipe ended", &mut read).await;
            // No link can be established once the peer's pipe has ended. This side closes only
            // after it counted every established link lost, so its patience to find the peer
            // again started before its linger and runs out first.
            let established = written.now().established;
            dog.reach("every established link lost", &mut written, |state| {
                state.lost >= established
            })
            .await;
            writing.close();
            let settled = dog.settled("the closed pipe ended", &mut written).await;
            assert_eq!(settled.ended, Some(End::Delivered), "{settled:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_written_before_a_drop_are_still_delivered() {
    watched(
        "bytes_written_before_a_drop_are_still_delivered",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [writer, reader] = portals(&community.manifest, 2).try_into().unwrap();
            let mut writing = writer.connect(&[loopback()], vec![]).unwrap();
            let mut reading = reader.connect(&[loopback()], vec![]).unwrap();
            // Taken first: it outlives the handle.
            let (mut written, mut read) = (writing.state(), reading.state());
            dog.show("the dropped pipe", &written);
            dog.show("the reading pipe", &read);

            dog.event(
                "the writer's pipe took the first byte",
                writing.write_all(b"x"),
            )
            .await
            .unwrap();
            let mut first = [0; 1];
            dog.event("the first byte arrived", reading.read_exact(&mut first))
                .await
                .unwrap();
            // Written, then dropped at once: the bytes are still in flight.
            let rest = pattern(3, 400_000);
            dog.event("the writer's pipe took the rest", writing.write_all(&rest))
                .await
                .unwrap();
            drop(writing);

            let mut received = Vec::new();
            dog.event(
                "the rest and the end arrived",
                reading.read_to_end(&mut received),
            )
            .await
            .unwrap();
            assert!(
                received == rest,
                "{} of {} bytes",
                received.len(),
                rest.len()
            );
            reading.close();
            let read = dog.settled("the reading pipe ended", &mut read).await;
            assert_eq!(read.ended, Some(End::Delivered), "{read:?}");
            let written = dog.settled("the dropped pipe ended", &mut written).await;
            assert_eq!(written.ended, Some(End::Delivered), "{written:?}");
            assert_eq!(written.local, Local::Closed, "{written:?}");
        },
    )
    .await;
}
