// SPDX-License-Identifier: BUSL-1.1
//! The testing surface as a crate built on Portal uses it: a community deployed on a network in
//! memory, and members on it, on Tokio's paused clock or a portal clock the test moves.

use std::{net::SocketAddr, time::Duration};

use portal::{
    End, Event, GROUP_SECRET_BYTES, PortalKey, PortalStatus,
    manifest::Manifest,
    testing::{Clock, Network, PublicationStatus},
};
use portal_dropspot::testing::{Community, settings};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::Instant,
};

/// Far longer than anything here takes on the paused clock. A test that waits on something that
/// never comes fails at this bound, which the paused clock reaches as soon as nothing is left to
/// do, so a hang fails at once and names what it waited for.
const BOUND: Duration = Duration::from_secs(3_600);

async fn within<T>(what: &str, reached: impl Future<Output = T>) -> T {
    tokio::time::timeout(BOUND, reached)
        .await
        .unwrap_or_else(|_| panic!("never reached: {what}"))
}

#[tokio::test(start_paused = true)]
async fn two_members_rendezvous_and_hold_a_session_on_the_paused_clock() {
    let community = Community::in_memory(settings(2)).unwrap();
    let started = Instant::now();
    let (first, second) = (community.portal().unwrap(), community.portal().unwrap());
    let observed = [first.state(), second.state()];

    let message = |seed: u8| -> Vec<u8> {
        (0..100_000u32)
            .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    };
    let exchange = |portal: portal::Portal, seed: u8| async move {
        let write = async {
            let mut ours = portal.open_stream().await.unwrap();
            ours.write_all(&message(seed)).await.unwrap();
            ours.shutdown().await.unwrap();
        };
        let read = async {
            let mut theirs = portal.accept_stream().await.unwrap();
            theirs.shutdown().await.unwrap();
            let mut received = Vec::new();
            theirs.read_to_end(&mut received).await.unwrap();
            received
        };
        let ((), received) = tokio::join!(write, read);
        portal.close();
        received
    };
    let (at_first, at_second) = within("both sides' bytes read to their end", async {
        tokio::join!(exchange(first, 1), exchange(second, 2))
    })
    .await;
    assert!(at_first == message(2), "the first portal read other bytes");
    assert!(
        at_second == message(1),
        "the second portal read other bytes"
    );

    for mut state in observed {
        let ended = within("a session ended", state.settled()).await;
        assert_eq!(ended.ended(), Some(End::Delivered), "{ended:?}");
        within("a pipe linked", state.wait_for(PortalStatus::Linked))
            .await
            .unwrap();
        let failures: Vec<_> = state
            .journal()
            .into_iter()
            .filter(|event| matches!(event, Event::FailureOccurred(_)))
            .collect();
        assert!(failures.is_empty(), "{failures:?}");
    }
    // The rendezvous took rounds of the community, and so time on the paused clock: the clock
    // moved, as Portal's timers fell due.
    let round = Duration::from_millis(settings(2).community.round_period_ms);
    assert!(started.elapsed() >= round, "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_request_deadline_passes_on_the_paused_clock_not_the_wall_clock() {
    // A community whose Dropspots are listed on the network but never served: a read gets no
    // answer, and ends at its deadline of a minute.
    let deadline = Duration::from_secs(60);
    let mut silent = settings(2);
    silent.community.request_deadline_ms = deadline.as_millis() as u64;
    silent.community.well_known_port = 443;
    let manifest = Manifest::new(silent).unwrap();
    let mut secret = [7; GROUP_SECRET_BYTES];
    let key = PortalKey::from_secret(manifest, "test".to_owned(), &mut secret).unwrap();
    let member = Network::new().member(key);

    let wall = std::time::Instant::now();
    let started = Instant::now();
    let catcher = member.catcher();
    let mut state = catcher.state();
    let failed = within(
        "a read that fails",
        state.until(|state| state.catch.failed_reads >= 1),
    )
    .await
    .unwrap();
    assert_eq!(failed.catch.reads, 0, "{failed:?}");
    assert_eq!(
        started.elapsed(),
        deadline,
        "it ends at its deadline, not before"
    );
    assert!(
        wall.elapsed() < deadline,
        "a minute on the paused clock took {:?} of wall time",
        wall.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_portal_clock_the_test_moves_emits_rounds_only_when_moved() {
    const START_MS: i64 = 1_700_000_000_000;
    let community = Community::in_memory(settings(2)).unwrap();
    let (clock, time) = Clock::manual(START_MS);
    let member = community.member_with(clock);
    let period = member.parameters().round_period_ms;
    let pitcher = member
        .pitcher(&[SocketAddr::from(([127, 0, 0, 1], 0))])
        .unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    let mut state = publication.state();

    // The first round comes at once.
    let first = within(
        "the first round",
        state.until(|state| state.writes.rounds == 1),
    )
    .await
    .unwrap();
    assert_eq!(first.last_witnessed_ms, Some(START_MS));
    assert_eq!(first.next_due_ms, Some(START_MS + period as i64));

    // Tokio's clock runs on for a minute, and every write of the round is answered, but the
    // portal clock stays where the test left it: no round falls due.
    within(
        "the first round's writes",
        state.until(|state| state.writes.stored == 2),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    let waited = state.now();
    assert_eq!(waited.writes.rounds, 1, "{waited:?}");
    assert_eq!(time.now_ms(), START_MS);

    // A millisecond short of the next round, still none; at it, the next round.
    time.advance_ms(period - 1);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(state.now().writes.rounds, 1);
    time.advance_ms(1);
    let second = within(
        "the second round",
        state.until(|state| state.writes.rounds == 2),
    )
    .await
    .unwrap();
    assert_eq!(second.last_witnessed_ms, Some(START_MS + period as i64));
    assert_eq!(second.status, PublicationStatus::Active);
}

/// One way across the network is all that it takes, from either side: each sends on the tunnel that
/// it caught, where it opens the stream's request itself and doesn't wait for the answer.
#[tokio::test(start_paused = true)]
async fn what_is_said_on_a_new_stream_arrives_with_its_request() {
    let latency = Duration::from_millis(100);
    let network = Network::with_latency(latency);
    let community = Community::on(&network, settings(2)).unwrap();
    let sides = [community.portal().unwrap(), community.portal().unwrap()];
    // The session starts.
    for (from, to) in [(0, 1), (1, 0)] {
        let _opened = sides[from].open_stream().await.unwrap();
        within("a stream", sides[to].accept_stream()).await.unwrap();
    }
    tokio::time::sleep(10 * latency).await;
    for (from, to) in [(0, 1), (1, 0)] {
        let asked = Instant::now();
        let mut opened = sides[from].open_stream().await.unwrap();
        opened.write_all(b"?").await.unwrap();
        let mut taken = within("the stream", sides[to].accept_stream())
            .await
            .unwrap();
        within("its byte", taken.read_u8()).await.unwrap();
        let took = asked.elapsed();
        assert!(took < 2 * latency, "{took:?}");
    }
}
