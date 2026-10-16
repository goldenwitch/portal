//! Step 4: Publish

use std::net::SocketAddr;

use portal::{Clock, Failure, Portal, PublicationPhase, Unreachable};

use crate::support::{
    network::{deploy, group, loopback, portals},
    watchdog::watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_publication_emits_one_round_every_round_period() {
    watched(
        "a_publication_emits_one_round_every_round_period",
        |dog| async move {
            const START_MS: i64 = 1_700_000_000_000;
            const ROUNDS: u64 = 10;
            let community = deploy(4, |settings| {
                settings.community.dropspots_written_per_round = 3
            });
            let [key] = group(&community.manifest, "test-group", 1)
                .try_into()
                .unwrap();
            // The portal clock moves only when the test moves it, so each round's time is exact.
            let (clock, time) = Clock::manual(START_MS);
            let portal = Portal::from_key_with(key, clock);
            let period = portal.parameters().round_period_ms;
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let mut state = publication.state();
            let at = |round: u64| START_MS + i64::try_from(round * period).unwrap();

            // The first round comes at once, and each next one when the clock reaches its slot
            // on the grid, not before.
            for k in 0..ROUNDS {
                let emitted = dog
                    .reach(&format!("round {k} emitted"), &mut state, |state| {
                        state.writes.rounds > k
                    })
                    .await;
                assert_eq!(emitted.phase, PublicationPhase::Active, "{emitted:?}");
                assert_eq!(emitted.writes.rounds, k + 1, "{emitted:?}");
                assert_eq!(emitted.last_witnessed_ms, Some(at(k)), "{emitted:?}");
                assert_eq!(emitted.next_due_ms, Some(at(k + 1)), "{emitted:?}");
                assert_eq!(emitted.writes.launched, 3 * (k + 1), "{emitted:?}");
                assert_eq!(emitted.writes.unwritten_rounds, 0, "{emitted:?}");
                if k + 1 < ROUNDS {
                    time.advance_ms(period);
                }
            }

            publication.retire();
            assert_eq!(publication.state().now().phase, PublicationPhase::Retired);
            // The next round falls due, and none comes.
            time.advance_ms(period);
            let retired = dog
                .settled("every write of the retired publication done", &mut state)
                .await;
            assert_eq!(retired.phase, PublicationPhase::Retired, "{retired:?}");
            assert_eq!(retired.writes.rounds, ROUNDS, "{retired:?}");
            assert_eq!(retired.writes.launched, 3 * ROUNDS, "{retired:?}");
            assert_eq!(retired.next_due_ms, None, "{retired:?}");
            assert_eq!(
                state.until(|state| state.writes.rounds > ROUNDS).await,
                Err(Unreachable(retired)),
                "a settled publication emits no more rounds"
            );
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn at_most_max_active_publications_are_active() {
    let community = deploy(2, |settings| settings.lifecycle.max_active_publications = 2);
    let [portal] = portals(&community.manifest, 1).try_into().unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let addresses = pitcher.local_addresses().to_vec();

    let first = pitcher.publish(addresses.clone()).unwrap();
    let _second = pitcher.publish(addresses.clone()).unwrap();
    let refused = pitcher.publish(addresses.clone()).unwrap_err();
    assert_eq!(refused.failure(), Failure::CapacityExceeded);

    drop(first);
    pitcher.publish(addresses).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_publication_seals_only_literal_addresses_that_fit() {
    let community = deploy(2, |settings| settings.community.window_rounds = 40);
    let [portal] = portals(&community.manifest, 1).try_into().unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();

    // Forty windows of four IPv6 addresses each do not fit in a 4096-byte slot.
    let wide: Vec<SocketAddr> = (1..=4)
        .map(|host| format!("[2001:db8::{host}]:7000").parse().unwrap())
        .collect();
    assert_eq!(
        pitcher.publish(wide).unwrap_err().failure(),
        Failure::CapacityExceeded
    );

    let port = pitcher.local_addresses()[0].port();
    for addresses in [
        vec![],
        vec![SocketAddr::from(([127, 0, 0, 1], 0))],
        vec![SocketAddr::from(([127, 0, 0, 1], port)); 2],
        vec!["[::ffff:127.0.0.1]:7000".parse().unwrap()],
        (1..=5)
            .map(|host| SocketAddr::from(([127, 0, 0, host], port)))
            .collect(),
    ] {
        assert_eq!(
            pitcher.publish(addresses.clone()).unwrap_err().failure(),
            Failure::InvalidMessage,
            "{addresses:?}"
        );
    }
    pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
}
