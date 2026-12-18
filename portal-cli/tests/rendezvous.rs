// SPDX-License-Identifier: BUSL-1.1
//! Portals of one group find each other through a deployed community and carry streams,
//! whichever tunnels form between them.

mod support;

use std::{
    future::Future,
    io::ErrorKind,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
};

use portal::{
    End, Ending, Event, Extension, Extensions, Failure, GROUP_SECRET_BYTES, Local, NotStarted,
    Opener, Portal, PortalKey, PortalState, PortalStatus, PortalStream, Surface, testing::Member,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use support::{
    Scratch,
    network::{deploy, group, members, silent, surface},
    watchdog::{Dog, WATCHDOG, watched},
};

/// Writes `message` on a stream this side opens and reads the stream the peer opened to its end,
/// as the `open` example does, then closes: everything the other side wrote, and the state the
/// session settled in. The watchdog shows the session as `pipe`.
async fn exchange(
    dog: &Dog,
    pipe: &str,
    connection: Portal,
    message: Vec<u8>,
) -> (Vec<u8>, PortalState) {
    let mut state = dog.show(pipe, connection.state());
    let write = async {
        let mut ours = connection.open_stream().await.unwrap();
        ours.write_all(&message).await.unwrap();
        ours.shutdown().await.unwrap();
    };
    let read = async {
        let mut theirs = connection.accept_stream().await.unwrap();
        theirs.shutdown().await.unwrap();
        let mut received = Vec::new();
        theirs.read_to_end(&mut received).await.unwrap();
        received
    };
    let ((), received) = dog
        .event(
            &format!("{pipe}: its bytes written and the peer's read to their end"),
            async { tokio::join!(write, read) },
        )
        .await;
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
        let first = first.open(surface()).unwrap();
        let second = second.open(surface()).unwrap();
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
    watched(|dog| request_and_reply(dog, surface(), surface()));
}

// The same conversation when only one of the two can be reached, whichever of them serves.
#[test]
fn a_request_and_reply_protocol_runs_when_only_the_server_can_be_reached() {
    watched(|dog| request_and_reply(dog, surface(), Surface::none()));
}

#[test]
fn a_request_and_reply_protocol_runs_when_only_the_client_can_be_reached() {
    watched(|dog| request_and_reply(dog, Surface::none(), surface()));
}

async fn request_and_reply(dog: Dog, server_surface: Surface, client_surface: Surface) {
    const ROUNDS: u64 = 200;
    let community = deploy(4, |_| {});
    let [server, client] = members(&community.manifest);
    let serving = server.open(server_surface).unwrap();
    let asking = client.open(client_surface).unwrap();
    let mut served = dog.show("the server's portal", serving.state());
    let mut asked = dog.show("the client's portal", asking.state());

    let serve = async {
        // The client opens one stream and asks on it; the server answers on the same stream.
        let stream = dog
            .event("the client's stream", serving.accept_stream())
            .await
            .unwrap();
        let mut stream = BufReader::new(stream);
        let (mut line, mut answered) = (String::new(), 0);
        // Each request is two numbers, and its answer their sum.
        while stream.read_line(&mut line).await.unwrap() > 0 {
            let sum: u64 = line
                .split_whitespace()
                .map(|n| n.parse::<u64>().unwrap())
                .sum();
            let answer = format!("{sum}\n");
            stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
            answered += 1;
            line.clear();
        }
        // The client's half ended: the server ends its own.
        stream.get_mut().shutdown().await.unwrap();
        drop(stream);
        serving.close();
        answered
    };
    let ask = async {
        let mut stream = BufReader::new(asking.open_stream().await.unwrap());
        let (mut line, mut severed) = (String::new(), 0);
        for round in 0..ROUNDS {
            if round == ROUNDS / 2 {
                severed = dog
                    .event("every established link severed", asking.sever_tunnels())
                    .await;
                assert!(severed >= 1);
            }
            let request = format!("{round} {}\n", 2 * round);
            stream
                .get_mut()
                .write_all(request.as_bytes())
                .await
                .unwrap();
            line.clear();
            dog.event("the answer to a request", stream.read_line(&mut line))
                .await
                .unwrap();
            // Every answer is its own request's: none lost, repeated, or out of turn.
            assert_eq!(line, format!("{}\n", 3 * round), "round {round}");
        }
        stream.get_mut().shutdown().await.unwrap();
        line.clear();
        let rest = dog
            .event("the server's end", stream.read_line(&mut line))
            .await;
        assert_eq!(rest.unwrap(), 0, "{line:?}");
        drop(stream);
        asking.close();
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
fn a_portal_that_can_be_reached_and_one_that_cannot_carry_bytes() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitching, catching] = members(&community.manifest);
        let pitching = pitching.open(surface()).unwrap();
        let catching = catching.open(Surface::none()).unwrap();
        // Only a portal with a surface reads knocks anywhere.
        assert_eq!(pitching.listening_at().len(), 1);
        assert!(catching.listening_at().is_empty());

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
        // The one that can be reached published, and the one that cannot wrote to no Dropspot
        // and read no knock: it found its peer only by polling.
        assert!(pitched.writes.launched > 0, "{pitched:?}");
        assert_eq!(
            (caught.writes.launched, caught.pitch.datagrams),
            (0, 0),
            "{caught:?}"
        );
        assert!(caught.catch.reads > 0, "{caught:?}");
    });
}

/// A portal returns before its peer is found. Its state says when the session has started, which
/// waits for a peer, and how it ended.
#[test]
fn a_sessions_state_says_when_it_started_and_how_it_ended() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [first, second] = members(&community.manifest);
        let first = first.open(surface()).unwrap();
        let started = first.state();
        // No other member is open, so nothing can start the session, however long it looks.
        let mut looking = started.clone();
        dog.event(
            "the first portal looked",
            looking.until(|state| state.catch.reads > 0 && state.writes.stored > 0),
        )
        .await
        .unwrap();
        let mut waiting = std::pin::pin!(started.started());
        let pending = std::future::poll_fn(|context| {
            std::task::Poll::Ready(waiting.as_mut().poll(context).is_pending())
        })
        .await;
        assert!(pending, "{:?}", started.now());

        let second = second.open(surface()).unwrap();
        let other = second.state();
        dog.event("the first session started", started.started())
            .await
            .unwrap();
        assert!(
            started.now().progress.established > 0,
            "{:?}",
            started.now()
        );
        let ((_, _), (_, _)) = tokio::join!(
            exchange(&dog, "the second pipe", second, b"hi".to_vec()),
            exchange(&dog, "the first pipe", first, b"hello".to_vec())
        );
        // Once it has started, it says so whatever it is doing now, and once it has ended, how.
        assert!(started.started().await.is_ok());
        assert_eq!(started.ended().await, End::Delivered);
        assert_eq!(other.ended().await, End::Delivered);
    });
}

/// A session that ends before any peer is found says how, where its start was awaited.
#[test]
fn a_session_aborted_before_it_starts_says_how_it_ended() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [member] = members(&community.manifest);
        let lone = member.open(surface()).unwrap();
        let state = lone.state();
        lone.abort();
        let started = dog.event("the start given up", state.started()).await;
        assert_eq!(started, Err(NotStarted(End::Abandoned)));
        assert_eq!(state.ended().await, End::Abandoned);
    });
}

/// A portal listening at every address of its host is found at the one that leads to the
/// community's Dropspots: here, loopback.
#[test]
fn a_portal_listening_on_every_address_is_found_where_the_dropspots_are_reached() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [everywhere, nowhere] = members(&community.manifest);
        let any = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
        let everywhere = everywhere.open(Surface::listen(&[any])).unwrap();
        assert!(everywhere.listening_at()[0].ip().is_unspecified());
        let nowhere = nowhere.open(Surface::none()).unwrap();
        let ((at_nowhere, _), (at_everywhere, _)) = tokio::join!(
            exchange(&dog, "the unreachable pipe", nowhere, b"hi".to_vec()),
            exchange(
                &dog,
                "the pipe on every address",
                everywhere,
                b"hello".to_vec()
            )
        );
        assert_eq!(
            (at_nowhere.as_slice(), at_everywhere.as_slice()),
            (&b"hello"[..], &b"hi"[..])
        );
    });
}

/// A portal listening at every address of a family no Dropspot of its community has cannot say
/// where it is reached, and says so.
#[test]
fn listening_on_every_address_of_a_family_with_no_dropspot_fails_to_open() {
    watched(|_dog| async move {
        let community = deploy(4, |_| {});
        let [member] = members(&community.manifest);
        let any = SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0));
        let failure = member.open(Surface::listen(&[any])).err().unwrap();
        assert_eq!(failure.failure(), Failure::InvalidState, "{failure}");
    });
}

/// A portal runs on Tokio's tasks: opened outside a runtime, it fails rather than panics.
#[test]
fn a_portal_opened_outside_a_tokio_runtime_fails() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // The community's Dropspots run on the runtime; the portal is opened once it is left.
    let community = {
        let _inside = runtime.enter();
        deploy(4, |_| {})
    };
    let [member] = members(&community.manifest);
    let failure = member.open(Surface::none()).err().unwrap();
    assert_eq!(failure.failure(), Failure::InvalidState, "{failure}");
}

/// A portal says what its group agreed on when it was minted: its community's manifest, and the
/// group's extensions, for an extension layer to read.
#[test]
fn a_portal_shows_its_community_and_its_groups_extensions() {
    watched(|_dog| async move {
        let community = deploy(4, |_| {});
        let extensions =
            Extensions::new([("layer".to_owned(), Extension::new(b"agreed".to_vec()))].into())
                .unwrap();
        let mut secret = [7; GROUP_SECRET_BYTES];
        let key = PortalKey::with_extensions(
            community.manifest.clone(),
            "layered".to_owned(),
            extensions,
            &mut secret,
        )
        .unwrap();
        let portal = Portal::open(key, Surface::none()).unwrap();
        assert_eq!(
            portal.manifest().hash_file(),
            community.manifest.hash_file()
        );
        let layer = portal.group_extensions().get("layer").unwrap();
        assert_eq!(layer.value(), b"agreed");
    });
}

#[test]
fn two_portals_opened_from_one_key_file_carry_bytes() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let scratch = Scratch::new("open");
        let key = scratch.file("portal.key", group(&community.manifest, "open").to_file());
        // The README's sketch: each member opens the key at an address, then writes and reads.
        let alice = Portal::open(portal::turn(&key).unwrap(), surface()).unwrap();
        let bob = Portal::open(portal::turn(&key).unwrap(), surface()).unwrap();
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
        let connection = member.open(surface()).unwrap();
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
    watched(|dog| severed_and_rejoined(dog, surface(), surface()));
}

// The writer severs its links as soon as it has them, so the other end may not have heard that
// the session started. Whichever end can be reached, the two still find each other again.
#[test]
fn a_severed_pipe_rejoins_when_only_the_writer_can_be_reached() {
    watched(|dog| severed_and_rejoined(dog, surface(), Surface::none()));
}

#[test]
fn a_severed_pipe_rejoins_when_only_the_reader_can_be_reached() {
    watched(|dog| severed_and_rejoined(dog, Surface::none(), surface()));
}

/// A writer and a reader, reached at `writer_surface` and `reader_surface`, carry a stream whose
/// every established link the writer severs mid-stream.
async fn severed_and_rejoined(dog: Dog, writer_surface: Surface, reader_surface: Surface) {
    let community = deploy(4, |_| {});
    let [writer, reader] = members(&community.manifest);
    let writing = writer.open(writer_surface).unwrap();
    let reading = reader.open(reader_surface).unwrap();
    let mut writer_state = dog.show("the writer's pipe", writing.state());
    let mut reader_state = dog.show("the reader's pipe", reading.state());
    // What a failed write reports: where both sessions stood.
    let (writer_view, reader_view) = (writing.state(), reading.state());

    let sent = pattern(5, 3_000_000);
    let write = async {
        let mut stream = writing.open_stream().await.unwrap();
        let mut severed = 0;
        for (index, chunk) in sent.chunks(100_000).enumerate() {
            dog.event("the writer's stream took a chunk", stream.write_all(chunk))
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "chunk {index}: {error}\nthe writer: {:?}\nthe reader: {:?}",
                        writer_view.now(),
                        reader_view.now()
                    )
                });
            if index == 10 {
                // A stream holds less than this unacknowledged, so the severing comes
                // mid-stream.
                severed = dog
                    .event("every established link severed", writing.sever_tunnels())
                    .await;
                assert!(severed >= 1);
            }
        }
        dog.event("the writer's end", stream.shutdown())
            .await
            .unwrap();
        drop(stream);
        writing.close();
        (
            severed,
            dog.settled("the writer's pipe ended", &mut writer_state)
                .await,
        )
    };
    let read = async {
        let mut stream = dog
            .event("the writer's stream", reading.accept_stream())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut received = Vec::new();
        dog.event(
            "every byte and the end arrived",
            stream.read_to_end(&mut received),
        )
        .await
        .unwrap();
        drop(stream);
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
        let first = first.open(surface()).unwrap();
        let second = second.open(surface()).unwrap();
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
        let outsider = outsider.open(surface()).unwrap();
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
        // It finds its peer again, under its own key, and carries a stream.
        let mut stream = first.open_stream().await.unwrap();
        dog.event("the first pipe took bytes", stream.write_all(b"again"))
            .await
            .unwrap();
        let mut arrived = dog
            .event("the stream arrived", second.accept_stream())
            .await
            .unwrap();
        let mut buffer = [0; 5];
        dog.event("the bytes arrived", arrived.read_exact(&mut buffer))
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
        let staying = staying.open(surface()).unwrap();
        let gone = leaving.open(surface()).unwrap();
        let mut stays = dog.show("the staying pipe", staying.state());
        let mut went = dog.show("the vanishing pipe", gone.state());
        let mut sending = gone.open_stream().await.unwrap();
        dog.event(
            "the vanishing pipe took the first bytes",
            sending.write_all(b"first"),
        )
        .await
        .unwrap();
        let mut stream = dog
            .event("the stream arrived", staying.accept_stream())
            .await
            .unwrap();
        let mut buffer = [0; 5];
        dog.event("the first bytes arrived", stream.read_exact(&mut buffer))
            .await
            .unwrap();

        // The peer vanishes without ending its side.
        gone.abort();
        let mut rest = Vec::new();
        let read = dog
            .event("the pipe broke", stream.read_to_end(&mut rest))
            .await;
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        let broken = dog.settled("the staying pipe ended", &mut stays).await;
        assert_eq!(stream.ending(), Some(Ending::Unfinished(End::Broken)));
        assert_eq!(broken.ended(), Some(End::Broken), "{broken:?}");
        // The rejoin budget ran out, which is a failure of its own category.
        let failure = dog
            .event("the pipe's failure", stays.wait_for_failure())
            .await;
        assert_eq!(failure.ok(), Some(Failure::DeadlineExceeded));
        let write = dog
            .event("a write to the broken pipe", stream.write_all(b"more"))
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
        let early = early.open(surface()).unwrap();
        let mut closing = dog.show("the early pipe", early.state());
        let mut stream = early.open_stream().await.unwrap();
        dog.event("the early pipe took its bytes", stream.write_all(EARLY))
            .await
            .unwrap();
        // The stream let go, and the session closed, before the late portal exists.
        drop(stream);
        early.close();
        let closed = dog
            .reach("the early pipe took every byte", &mut closing, |state| {
                state.progress.written == EARLY.len() as u64
            })
            .await;
        assert_eq!(closed.progress.tunnels, 0, "{closed:?}");

        let late = late.open(surface()).unwrap();
        let mut lately = dog.show("the late pipe", late.state());
        let mut arrived = dog
            .event("the early stream arrived", late.accept_stream())
            .await
            .unwrap();
        dog.event("the late pipe's end", arrived.shutdown())
            .await
            .unwrap();
        let mut received = Vec::new();
        dog.event(
            "the early bytes and their end arrived",
            arrived.read_to_end(&mut received),
        )
        .await
        .unwrap();
        assert_eq!(received, EARLY);
        drop(arrived);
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
            members::<3>(&community.manifest).map(|member| member.open(surface()).unwrap());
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
fn an_aborted_pipe_settles_with_an_outcome_for_every_write() {
    watched(|dog| async move {
        // Its Dropspots never answer, so every write is in flight until its request deadline.
        let manifest = silent(4, |_| {});
        let [member] = members(&manifest);
        let connection = member.open(surface()).unwrap();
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

/// Pairs two sessions, writes and ends a stream one side opens, and waits until the stream is
/// done for the writer: the reader read it and acknowledged its end, and ended its own half.
/// The watchdog shows both sessions.
async fn delivered_one_way(
    dog: &Dog,
    writer: &Arc<Member>,
    reader: &Arc<Member>,
) -> (Portal, Portal) {
    let writing = writer.open(surface()).unwrap();
    let reading = reader.open(surface()).unwrap();
    let mut written = dog.show("the writer's pipe", writing.state());
    dog.show("the reader's pipe", reading.state());
    let mut stream = writing.open_stream().await.unwrap();
    dog.event(
        "the writer's stream took its bytes",
        stream.write_all(b"hello"),
    )
    .await
    .unwrap();
    dog.event("the writer's end", stream.shutdown())
        .await
        .unwrap();
    let mut arrived = dog
        .event("the stream arrived", reading.accept_stream())
        .await
        .unwrap();
    let mut received = Vec::new();
    dog.event(
        "the bytes and the end arrived",
        arrived.read_to_end(&mut received),
    )
    .await
    .unwrap();
    assert_eq!(received, b"hello");
    arrived.shutdown().await.unwrap();
    // The writer learns the reader's application read every byte, and lets the stream go.
    let ending = dog.event("the writer's stream done", stream.close()).await;
    assert_eq!(ending, Ending::Finished);
    // The session's own state follows on its next pass.
    dog.reach(
        "the writer's session counts it done",
        &mut written,
        |state| state.progress.done == 1,
    )
    .await;
    (writing, reading)
}

#[test]
fn a_pipe_closed_after_its_peer_is_lost_is_delivered_if_its_end_arrived() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [writer, reader] = members(&community.manifest);
        let (writing, reading) = delivered_one_way(&dog, &writer, &reader).await;
        let (mut written, mut read) = (writing.state(), reading.state());
        // The peer vanishes without ending its side: its pipe aborts, which closes every tunnel
        // and stops it finding, so nothing links the two again.
        reading.abort();
        dog.settled("the peer's pipe ended", &mut read).await;
        // This side closes only after it counted every established link lost, so its patience to
        // find the peer again started before its linger and runs out first.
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
        let writing = writer.open(surface()).unwrap();
        let reading = reader.open(surface()).unwrap();
        // Taken first: it outlives the handle.
        let mut written = dog.show("the dropped pipe", writing.state());
        let mut read = dog.show("the reading pipe", reading.state());

        let mut stream = writing.open_stream().await.unwrap();
        dog.event(
            "the writer's stream took the first byte",
            stream.write_all(b"x"),
        )
        .await
        .unwrap();
        let mut arrived = dog
            .event("the stream arrived", reading.accept_stream())
            .await
            .unwrap();
        let mut first = [0; 1];
        dog.event("the first byte arrived", arrived.read_exact(&mut first))
            .await
            .unwrap();
        // Written, then the stream and the session dropped at once: the bytes are still in
        // flight.
        let rest = pattern(3, 400_000);
        dog.event("the writer's stream took the rest", stream.write_all(&rest))
            .await
            .unwrap();
        drop(stream);
        drop(writing);

        let mut received = Vec::new();
        dog.event(
            "the rest and the end arrived",
            arrived.read_to_end(&mut received),
        )
        .await
        .unwrap();
        assert!(
            received == rest,
            "{} of {} bytes",
            received.len(),
            rest.len()
        );
        drop(arrived);
        reading.close();
        let read = dog.settled("the reading pipe ended", &mut read).await;
        assert_eq!(read.ended(), Some(End::Delivered), "{read:?}");
        let written = dog.settled("the dropped pipe ended", &mut written).await;
        assert_eq!(written.ended(), Some(End::Delivered), "{written:?}");
        assert_eq!(written.local, Local::Closed, "{written:?}");
    });
}

/// The first byte of each of `count` streams names it; the rest is its pattern.
fn numbered(index: u8, length: usize) -> Vec<u8> {
    let mut bytes = vec![index];
    bytes.extend(pattern(index, length));
    bytes
}

/// Opens `count` streams at once, writing `numbered` bytes on each, and reads every stream the
/// peer opens to its end; returns what arrived on each, by the number its first byte gives.
async fn many_streams(
    dog: &Dog,
    connection: &Portal,
    count: u8,
    length: usize,
) -> Vec<(u8, Vec<u8>)> {
    let write = async {
        let mut writes = tokio::task::JoinSet::new();
        for index in 0..count {
            let mut stream = connection.open_stream().await.unwrap();
            writes.spawn(async move {
                stream.write_all(&numbered(index, length)).await.unwrap();
                stream.shutdown().await.unwrap();
            });
        }
        while let Some(written) = writes.join_next().await {
            written.unwrap();
        }
    };
    let read = async {
        let mut reads = tokio::task::JoinSet::new();
        for _ in 0..count {
            let mut stream: PortalStream = connection.accept_stream().await.unwrap();
            assert_eq!(stream.opener(), Opener::Peer);
            reads.spawn(async move {
                stream.shutdown().await.unwrap();
                let mut received = Vec::new();
                stream.read_to_end(&mut received).await.unwrap();
                (received[0], received)
            });
        }
        let mut arrived = Vec::new();
        while let Some(read) = reads.join_next().await {
            arrived.push(read.unwrap());
        }
        arrived.sort();
        arrived
    };
    let ((), arrived) = dog
        .event("every stream written, and the peer's read", async {
            tokio::join!(write, read)
        })
        .await;
    arrived
}

#[test]
fn many_streams_cross_one_session_both_ways_and_survive_a_lost_tunnel() {
    const STREAMS: u8 = 8;
    const LENGTH: usize = 200_000;
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [first, second] = members(&community.manifest);
        let first = first.open(surface()).unwrap();
        let second = second.open(surface()).unwrap();
        let mut first_state = dog.show("the first pipe", first.state());
        let mut second_state = dog.show("the second pipe", second.state());
        let cut = async {
            dog.wait_for(
                "the first pipe linked",
                &mut first.state(),
                PortalStatus::Linked,
            )
            .await;
            first.sever_tunnels().await
        };
        let (at_first, at_second, severed) = tokio::join!(
            many_streams(&dog, &first, STREAMS, LENGTH),
            many_streams(&dog, &second, STREAMS, LENGTH),
            cut,
        );
        assert!(severed >= 1);
        for arrived in [at_first, at_second] {
            assert_eq!(arrived.len(), STREAMS as usize);
            for (index, (number, bytes)) in arrived.into_iter().enumerate() {
                assert_eq!(number, index as u8);
                assert!(bytes == numbered(number, LENGTH), "stream {number}");
            }
        }
        first.close();
        second.close();
        for (what, state) in [
            ("the first pipe ended", &mut first_state),
            ("the second pipe ended", &mut second_state),
        ] {
            let ended = dog.settled(what, state).await;
            assert_eq!(ended.ended(), Some(End::Delivered), "{ended:?}");
            let progress = ended.progress;
            assert_eq!(
                (progress.opened, progress.arrived, progress.done),
                (STREAMS as u64, STREAMS as u64, 2 * STREAMS as u64),
                "{ended:?}"
            );
        }
    });
}

#[test]
fn a_reset_ends_one_stream_and_leaves_the_session_and_its_other_streams() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [first, second] = members(&community.manifest);
        let first = first.open(surface()).unwrap();
        let second = second.open(surface()).unwrap();
        let mut first_state = dog.show("the first pipe", first.state());
        let mut second_state = dog.show("the second pipe", second.state());

        let mut cancelled = first.open_stream().await.unwrap();
        let mut kept = first.open_stream().await.unwrap();
        cancelled.write_all(b"never mind").await.unwrap();
        kept.write_all(b"kept").await.unwrap();
        kept.shutdown().await.unwrap();
        let mut arrived = Vec::new();
        for _ in 0..2 {
            arrived.push(
                dog.event("a stream arrived", second.accept_stream())
                    .await
                    .unwrap(),
            );
        }
        arrived.sort_by_key(PortalStream::number);
        let [mut cancelled_there, mut kept_there] = <[_; 2]>::try_from(arrived).unwrap();
        let mut start = [0; 5];
        dog.event(
            "the first bytes arrived",
            cancelled_there.read_exact(&mut start),
        )
        .await
        .unwrap();

        cancelled.reset(42);
        let mut rest = Vec::new();
        let read = dog
            .event("the reset arrived", cancelled_there.read_to_end(&mut rest))
            .await;
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionReset);
        assert_eq!(cancelled_there.reset_by_peer(), Some(42));
        // Each side learns how it ended: reset, by whom, and with what code.
        let reset_here = Ending::Reset {
            code: 42,
            by_peer: false,
        };
        let reset_there = Ending::Reset {
            code: 42,
            by_peer: true,
        };
        assert_eq!(
            dog.event("the reset answered", cancelled.done()).await,
            reset_here
        );
        assert_eq!(
            dog.event("the reset taken", cancelled_there.done()).await,
            reset_there
        );
        let write = cancelled.write_all(b"more").await;
        assert_eq!(write.unwrap_err().kind(), ErrorKind::ConnectionReset);

        // The other stream carries on.
        let mut kept_bytes = Vec::new();
        kept_there.shutdown().await.unwrap();
        dog.event(
            "the kept stream's bytes",
            kept_there.read_to_end(&mut kept_bytes),
        )
        .await
        .unwrap();
        assert_eq!(kept_bytes, b"kept");
        drop((cancelled, kept, cancelled_there, kept_there));
        first.close();
        second.close();
        for (what, state) in [
            ("the first pipe ended", &mut first_state),
            ("the second pipe ended", &mut second_state),
        ] {
            let ended = dog.settled(what, state).await;
            assert_eq!(ended.ended(), Some(End::Delivered), "{ended:?}");
        }
    });
}
