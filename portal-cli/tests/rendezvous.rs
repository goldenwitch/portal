//! Portals of one group find each other through a deployed community and carry bytes,
//! whichever tunnels form between them.

mod support;

use std::{io::ErrorKind, sync::Arc, time::Duration};

use portal::{End, Event, Failure, Find, Local, Lost, Member, Portal, PortalState, PortalStatus};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use support::{
    Scratch,
    network::{both, deploy, group, loopback, members, silent},
    watchdog::{Dog, WATCHDOG, watched},
};

/// Writes `message` and ends this side while reading the peer's bytes to their end, then closes:
/// everything the other side wrote, and the state the pipe settled in. The watchdog shows the
/// pipe as `pipe`.
async fn exchange(
    dog: &Dog,
    pipe: &str,
    mut connection: Portal,
    message: Vec<u8>,
) -> (Vec<u8>, PortalState) {
    let mut state = dog.show(pipe, connection.state());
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

#[test]
fn two_portals_carry_bytes_both_ways() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [first, second] = members(&community.manifest);
        let first = first.connect(both()).unwrap();
        let second = second.connect(both()).unwrap();
        let observed = [first.state(), second.state()];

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
        for state in [first, second] {
            assert_eq!(state.ended(), Some(End::Delivered), "{state:?}");
            // Every link ended in the orderly close once everything arrived: none was lost.
            assert_eq!(state.progress.lost, 0, "{state:?}");
        }
        for mut state in observed {
            dog.wait_for("a pipe linked", &mut state, PortalStatus::Linked)
                .await;
            dog.wait_for("a pipe finished", &mut state, PortalStatus::Finished)
                .await;
            // A conversation that ran its course broke no rule on the way, its end included.
            let failures: Vec<_> = state
                .journal()
                .into_iter()
                .filter(|event| matches!(event, Event::FailureOccurred(_)))
                .collect();
            assert!(failures.is_empty(), "{failures:?}");
        }
    });
}

/// A toy protocol, spoken as an application would speak one over a portal: the client asks
/// for one sum on a line and waits for its answer before it asks for the next, and the server
/// answers each line as it comes. Halfway through, the client's tunnels are cut.
#[test]
fn a_request_and_reply_protocol_runs_over_a_portal_and_through_a_lost_tunnel() {
    watched(|dog| request_and_reply(dog, both(), both()));
}

// The same conversation between portals with one role each, whichever of them serves.
#[test]
fn a_request_and_reply_protocol_runs_when_the_server_only_pitches_and_the_client_only_catches() {
    watched(|dog| request_and_reply(dog, Find::pitch(&[loopback()]), Find::catch()));
}

#[test]
fn a_request_and_reply_protocol_runs_when_the_server_only_catches_and_the_client_only_pitches() {
    watched(|dog| request_and_reply(dog, Find::catch(), Find::pitch(&[loopback()])));
}

async fn request_and_reply(dog: Dog, server_finds: Find, client_finds: Find) {
    const ROUNDS: u64 = 200;
    let community = deploy(4, |_| {});
    let [server, client] = members(&community.manifest);
    let serving = server.connect(server_finds).unwrap();
    let asking = client.connect(client_finds).unwrap();
    let mut served = dog.show("the server's portal", serving.state());
    let mut asked = dog.show("the client's portal", asking.state());

    let serve = async {
        let mut portal = BufReader::new(serving);
        let (mut line, mut answered) = (String::new(), 0);
        // Each request is two numbers, and its answer their sum.
        while portal.read_line(&mut line).await.unwrap() > 0 {
            let sum: u64 = line
                .split_whitespace()
                .map(|n| n.parse::<u64>().unwrap())
                .sum();
            let answer = format!("{sum}\n");
            portal.get_mut().write_all(answer.as_bytes()).await.unwrap();
            answered += 1;
            line.clear();
        }
        // The client's stream ended: the server ends its own.
        portal.get_mut().shutdown().await.unwrap();
        let mut portal = portal.into_inner();
        portal.close();
        answered
    };
    let ask = async {
        let mut portal = BufReader::new(asking);
        let (mut line, mut severed) = (String::new(), 0);
        for round in 0..ROUNDS {
            if round == ROUNDS / 2 {
                severed = dog
                    .event(
                        "every established link severed",
                        portal.get_ref().sever_tunnels(),
                    )
                    .await;
                assert!(severed >= 1);
            }
            let request = format!("{round} {}\n", 2 * round);
            portal
                .get_mut()
                .write_all(request.as_bytes())
                .await
                .unwrap();
            line.clear();
            dog.event("the answer to a request", portal.read_line(&mut line))
                .await
                .unwrap();
            // Every answer is its own request's: none lost, repeated, or out of turn.
            assert_eq!(line, format!("{}\n", 3 * round), "round {round}");
        }
        portal.get_mut().shutdown().await.unwrap();
        line.clear();
        let rest = dog
            .event("the server's end", portal.read_line(&mut line))
            .await;
        assert_eq!(rest.unwrap(), 0, "{line:?}");
        let mut portal = portal.into_inner();
        portal.close();
        severed
    };
    let (answered, severed) = tokio::join!(serve, ask);
    assert_eq!(answered, ROUNDS);

    let served = dog.settled("the server's portal ended", &mut served).await;
    let asked = dog.settled("the client's portal ended", &mut asked).await;
    for state in [&served, &asked] {
        assert_eq!(state.ended(), Some(End::Delivered), "{state:?}");
    }
    // The conversation went on over a tunnel made after the cut.
    assert!(asked.progress.established > severed, "{asked:?}");
}

#[test]
fn a_portal_that_only_pitches_and_one_that_only_catches_carry_bytes() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitching, catching] = members(&community.manifest);
        let pitching = pitching.connect(Find::pitch(&[loopback()])).unwrap();
        let catching = catching.connect(Find::catch()).unwrap();
        // Only a portal that pitches reads knocks anywhere.
        assert_eq!(pitching.local_addresses().len(), 1);
        assert!(catching.local_addresses().is_empty());

        let (from_pitcher, from_catcher) = (pattern(3, 200_000), pattern(4, 300_000));
        let ((at_catcher, caught), (at_pitcher, pitched)) = tokio::join!(
            exchange(&dog, "the catching pipe", catching, from_catcher.clone()),
            exchange(&dog, "the pitching pipe", pitching, from_pitcher.clone())
        );
        assert!(at_pitcher == from_catcher, "the pitcher read other bytes");
        assert!(at_catcher == from_pitcher, "the catcher read other bytes");
        for state in [&pitched, &caught] {
            assert_eq!(state.ended(), Some(End::Delivered), "{state:?}");
        }
        // Each kept to its role: the pitcher read no Dropspot, and the catcher wrote to none and
        // read no knock.
        assert_eq!(pitched.catch.reads, 0, "{pitched:?}");
        assert!(pitched.writes.launched > 0, "{pitched:?}");
        assert_eq!(
            (caught.writes.launched, caught.pitch.datagrams),
            (0, 0),
            "{caught:?}"
        );
        assert!(caught.catch.reads > 0, "{caught:?}");
    });
}

#[test]
fn a_portal_gives_up_when_it_finds_no_peer_in_time() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [member] = members(&community.manifest);
        let mut lone = member
            .connect(Find::catch().within(Duration::from_secs(1)))
            .unwrap();
        let mut state = dog.show("the lone pipe", lone.state());
        let mut rest = Vec::new();
        let read = dog
            .event("the lone pipe gave up", lone.read_to_end(&mut rest))
            .await;
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        let ended = dog.settled("the lone pipe ended", &mut state).await;
        assert_eq!(ended.ended(), Some(End::Broken(Lost::Peer)), "{ended:?}");
        let failure = dog
            .event("the pipe's failure", state.wait_for_failure())
            .await;
        assert_eq!(failure.ok(), Some(Failure::DeadlineExceeded));
    });
}

#[test]
fn two_portals_opened_from_one_key_file_carry_bytes() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let scratch = Scratch::new("open");
        let key = scratch.file("portal.key", group(&community.manifest, "open").to_file());
        // The README's sketch: each member opens the key at an address, then writes and reads.
        let alice = Portal::open(&key, both()).unwrap();
        let bob = Portal::open(&key, both()).unwrap();
        let ((at_bob, bob), (at_alice, alice)) = tokio::join!(
            exchange(&dog, "Bob's portal", bob, b"hi".to_vec()),
            exchange(&dog, "Alice's portal", alice, b"hello".to_vec())
        );
        assert_eq!(
            (at_bob.as_slice(), at_alice.as_slice()),
            (&b"hello"[..], &b"hi"[..])
        );
        for state in [alice, bob] {
            assert_eq!(state.ended(), Some(End::Delivered), "{state:?}");
        }
    });
}

#[test]
fn a_lone_portal_never_knocks_itself() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [member] = members(&community.manifest);
        let mut connection = member.connect(both()).unwrap();
        let mut state = dog.show("the lone pipe", connection.state());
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
        assert_eq!(ended.ended(), Some(End::Delivered), "{ended:?}");
        assert_eq!(ended.catch.own, ended.catch.discoveries, "{ended:?}");
        assert_eq!(ended.catch.knocks, 0, "{ended:?}");
        assert_eq!(ended.pitch.datagrams, 0, "{ended:?}");
        assert_eq!(ended.progress.tunnels, 0, "{ended:?}");
    });
}

#[test]
fn a_severed_pipe_finds_its_peer_again_and_loses_nothing() {
    watched(|dog| severed_and_rejoined(dog, both(), both()));
}

// The writer severs its links as soon as it has them, so the other end may not have heard that
// the session started. Whichever end pitches, the two still find each other again.
#[test]
fn a_severed_pipe_rejoins_when_the_writer_only_pitches_and_the_reader_only_catches() {
    watched(|dog| severed_and_rejoined(dog, Find::pitch(&[loopback()]), Find::catch()));
}

#[test]
fn a_severed_pipe_rejoins_when_the_writer_only_catches_and_the_reader_only_pitches() {
    watched(|dog| severed_and_rejoined(dog, Find::catch(), Find::pitch(&[loopback()])));
}

/// A writer and a reader that find each other as `writer_finds` and `reader_finds` say carry a
/// stream whose every established link the writer severs mid-stream.
async fn severed_and_rejoined(dog: Dog, writer_finds: Find, reader_finds: Find) {
    let community = deploy(4, |_| {});
    let [writer, reader] = members(&community.manifest);
    let mut writing = writer.connect(writer_finds).unwrap();
    let mut reading = reader.connect(reader_finds).unwrap();
    let mut writer_state = dog.show("the writer's pipe", writing.state());
    let mut reader_state = dog.show("the reader's pipe", reading.state());
    // What a failed write reports: where both pipes stood.
    let (writer_view, reader_view) = (writing.state(), reading.state());

    let sent = pattern(5, 3_000_000);
    let write = async {
        let mut severed = 0;
        for (index, chunk) in sent.chunks(100_000).enumerate() {
            dog.event("the writer's pipe took a chunk", writing.write_all(chunk))
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "chunk {index}: {error}\nthe writer: {:?}\nthe reader: {:?}",
                        writer_view.now(),
                        reader_view.now()
                    )
                });
            if index == 10 {
                // The pipe buffers this much before any peer is found, so the severing comes
                // mid-stream.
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
    assert_eq!(written.ended(), Some(End::Delivered), "{written:?}");
    assert_eq!(read.ended(), Some(End::Delivered), "{read:?}");
    // A link was established again after every established one was severed.
    assert!(written.progress.established > severed, "{written:?}");
    assert!(read.progress.tunnels >= 2, "{read:?}");
}

#[test]
fn an_outsider_never_finds_a_sessions_rejoin() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [first, second, outsider] = members(&community.manifest);
        let mut first = first.connect(both()).unwrap();
        let mut second = second.connect(both()).unwrap();
        let mut first_state = dog.show("the first pipe", first.state());
        let mut second_state = dog.show("the second pipe", second.state());
        for (what, state) in [
            ("the first pipe linked", &mut first_state),
            ("the second pipe linked", &mut second_state),
        ] {
            dog.wait_for(what, state, PortalStatus::Linked).await;
        }

        // The session has started. Another member of the group now looks for a peer, and keeps
        // looking for as long as the test runs.
        let outsider = outsider.connect(both()).unwrap();
        let outside = dog.show("the outsider's pipe", outsider.state());

        // The session loses every tunnel. A tunnel the first pipe had not yet established when
        // it severed the rest carries the session on, so it severs until the second pipe has
        // no established link either.
        dog.event("the second pipe lost every established link", async {
            let lost = second_state.wait_for(PortalStatus::Rejoining);
            tokio::pin!(lost);
            loop {
                tokio::select! {
                    biased;
                    lost = &mut lost => break lost.map(drop),
                    severed = first.sever_tunnels() => assert!(severed >= 1),
                }
            }
        })
        .await
        .expect("the second pipe is still finding its peer");
        // It finds its peer again, under its own key, and carries bytes.
        dog.event("the first pipe took bytes", first.write_all(b"again"))
            .await
            .unwrap();
        let mut buffer = [0; 5];
        dog.event("the bytes arrived", second.read_exact(&mut buffer))
            .await
            .unwrap();
        assert_eq!(&buffer, b"again");

        // The outsider read the same Dropspots throughout, and met no one: it opened no pitch
        // of the rejoin, and neither end of the session opened one of its.
        let outside = outside.now();
        assert_eq!(outside.progress.tunnels, 0, "{outside:?}");
        assert_eq!(outside.catch.answered, 0, "{outside:?}");
        assert_eq!(outside.pitch.answered, 0, "{outside:?}");
        for state in [first_state.now(), second_state.now()] {
            assert_eq!(state.progress.refused, 0, "{state:?}");
        }
    });
}

#[test]
fn a_peer_that_vanishes_breaks_the_pipe() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [staying, leaving] = members(&community.manifest);
        let mut staying = staying.connect(both()).unwrap();
        let mut gone = leaving.connect(both()).unwrap();
        let mut stays = dog.show("the staying pipe", staying.state());
        let mut went = dog.show("the vanishing pipe", gone.state());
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

        // The peer vanishes without ending its side.
        gone.abort();
        leaving.retire();
        let mut rest = Vec::new();
        let read = dog
            .event("the pipe broke", staying.read_to_end(&mut rest))
            .await;
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        let broken = dog.settled("the staying pipe ended", &mut stays).await;
        assert_eq!(broken.ended(), Some(End::Broken(Lost::Peer)), "{broken:?}");
        // The rejoin budget ran out, which is a failure of its own category.
        let failure = dog
            .event("the pipe's failure", stays.wait_for_failure())
            .await;
        assert_eq!(failure.ok(), Some(Failure::DeadlineExceeded));
        let write = dog
            .event("a write to the broken pipe", staying.write_all(b"more"))
            .await;
        assert_eq!(write.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        let abandoned = dog.settled("the vanished pipe ended", &mut went).await;
        assert_eq!(abandoned.ended(), Some(End::Abandoned), "{abandoned:?}");
    });
}

#[test]
fn a_pipe_closed_before_any_peer_still_delivers() {
    const EARLY: &[u8] = b"written before anyone came";
    watched(|dog| async move {
        // The early pipe's patience runs from its close, so it must outlast finding the peer. It
        // outlasts the watchdog: the early pipe is delivered only once the peer has its bytes and
        // end, and a slow rendezvous stalls on the wait for them, not on an early pipe that gave
        // up.
        let community = deploy(4, |settings| {
            settings.lifecycle.rejoin_budget_seconds = 2 * WATCHDOG.as_secs()
        });
        let [early, late] = members(&community.manifest);
        let mut early = early.connect(both()).unwrap();
        let mut closing = dog.show("the early pipe", early.state());
        dog.event("the early pipe took its bytes", early.write_all(EARLY))
            .await
            .unwrap();
        // Closed before the late portal exists.
        early.close();
        let closed = dog
            .reach(
                "the early pipe read every byte and the end",
                &mut closing,
                |state| state.progress.local_ended,
            )
            .await;
        assert_eq!(closed.progress.written, EARLY.len() as u64, "{closed:?}");
        assert_eq!(closed.progress.tunnels, 0, "{closed:?}");

        let mut late = late.connect(both()).unwrap();
        let mut lately = dog.show("the late pipe", late.state());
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
        assert_eq!(early.ended(), Some(End::Delivered), "{early:?}");
        let late = dog.settled("the late pipe ended", &mut lately).await;
        assert_eq!(late.ended(), Some(End::Delivered), "{late:?}");
    });
}

#[test]
fn three_members_pair_two_and_never_mix_bytes() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let connections =
            members::<3>(&community.manifest).map(|member| member.connect(both()).unwrap());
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
    });
}

#[test]
fn a_retired_portal_breaks_a_pipe_without_a_tunnel() {
    watched(|dog| async move {
        let community = deploy(2, |_| {});
        let [member] = members(&community.manifest);
        let mut connection = member.connect(both()).unwrap();
        let mut state = dog.show("the pipe", connection.state());
        member.retire();
        let mut received = Vec::new();
        let read = dog
            .event("the pipe broke", connection.read_to_end(&mut received))
            .await;
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        // Broken by the retirement itself, not by patience running out.
        let broken = dog.settled("the pipe ended", &mut state).await;
        assert_eq!(
            broken.ended(),
            Some(End::Broken(Lost::Retired)),
            "{broken:?}"
        );
    });
}

#[test]
fn an_aborted_pipe_settles_with_an_outcome_for_every_write() {
    watched(|dog| async move {
        // Its Dropspots never answer, so every write is in flight until its request deadline.
        let manifest = silent(4, |_| {});
        let [member] = members(&manifest);
        let mut connection = member.connect(both()).unwrap();
        let mut state = dog.show("the pipe", connection.state());
        let launched = dog
            .reach("the first round's writes launched", &mut state, |state| {
                state.writes.launched >= 1
            })
            .await;
        assert_eq!(launched.writes.settled(), 0, "{launched:?}");
        connection.abort();
        let settled = dog.settled("the aborted pipe ended", &mut state).await;
        assert_eq!(settled.ended(), Some(End::Abandoned), "{settled:?}");
        assert_eq!(
            settled.writes.settled(),
            settled.writes.launched,
            "{settled:?}"
        );
    });
}

/// Pairs two connections, writes and ends one side's stream, and waits until the other side
/// read it and acknowledged its end. The watchdog shows both pipes.
async fn delivered_one_way(
    dog: &Dog,
    writer: &Arc<Member>,
    reader: &Arc<Member>,
    close: bool,
) -> (Portal, Portal) {
    let mut writing = writer.connect(both()).unwrap();
    let mut reading = reader.connect(both()).unwrap();
    let mut written = dog.show("the writer's pipe", writing.state());
    dog.show("the reader's pipe", reading.state());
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
        state.progress.end_acked
    })
    .await;
    (writing, reading)
}

#[test]
fn a_closed_pipe_whose_end_arrived_is_delivered_when_its_portal_retires() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [writer, reader] = members(&community.manifest);
        let (writing, mut reading) = delivered_one_way(&dog, &writer, &reader, true).await;
        let mut written = writing.state();
        // The peer vanishes without ending its side, after this side's member retired.
        writer.retire();
        reading.abort();
        let settled = dog.settled("the closed pipe ended", &mut written).await;
        assert_eq!(settled.ended(), Some(End::Delivered), "{settled:?}");
    });
}

#[test]
fn a_pipe_closed_after_its_peer_is_lost_is_delivered_if_its_end_arrived() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [writer, reader] = members(&community.manifest);
        let (mut writing, mut reading) = delivered_one_way(&dog, &writer, &reader, false).await;
        let (mut written, mut read) = (writing.state(), reading.state());
        // The peer vanishes without ending its side. Its member retires first, so it neither
        // catches nor answers a knock again. This side then loses every established link, and its
        // patience to find the peer again runs from the loss. Last, the peer's pipe aborts, so a
        // tunnel still being set up cannot link the two again.
        reader.retire();
        let severed = dog
            .event("every established link severed", writing.sever_tunnels())
            .await;
        assert!(severed >= 1);
        reading.abort();
        dog.settled("the peer's pipe ended", &mut read).await;
        // No link can be established once the peer's pipe has ended. This side closes only after
        // it counted every established link lost, so its patience to find the peer again started
        // before its linger and runs out first.
        let established = written.now().progress.established;
        dog.reach("every established link lost", &mut written, |state| {
            state.progress.lost >= established
        })
        .await;
        writing.close();
        let settled = dog.settled("the closed pipe ended", &mut written).await;
        assert_eq!(settled.ended(), Some(End::Delivered), "{settled:?}");
    });
}

#[test]
fn bytes_written_before_a_drop_are_still_delivered() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [writer, reader] = members(&community.manifest);
        let mut writing = writer.connect(both()).unwrap();
        let mut reading = reader.connect(both()).unwrap();
        // Taken first: it outlives the handle.
        let mut written = dog.show("the dropped pipe", writing.state());
        let mut read = dog.show("the reading pipe", reading.state());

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
        assert_eq!(read.ended(), Some(End::Delivered), "{read:?}");
        let written = dog.settled("the dropped pipe ended", &mut written).await;
        assert_eq!(written.ended(), Some(End::Delivered), "{written:?}");
        assert_eq!(written.local, Local::Closed, "{written:?}");
    });
}
