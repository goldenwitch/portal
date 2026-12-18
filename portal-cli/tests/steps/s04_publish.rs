// SPDX-License-Identifier: BUSL-1.1
//! Step 4: Publish

use std::net::SocketAddr;

use portal::{
    Failure, Unreachable,
    testing::{Clock, DropspotReader, Member, PublicationStatus, RequestError},
};

use crate::support::{
    network::{deploy, group, loopback, members, publishing, silent},
    watchdog::watched,
};

#[test]
fn a_publication_emits_one_round_every_round_period() {
    watched(|dog| async move {
        const START_MS: i64 = 1_700_000_000_000;
        const ROUNDS: u64 = 10;
        let community = deploy(4, |settings| {
            settings.community.dropspots_written_per_round = 3
        });
        // The portal clock moves only when the test moves it, so each round's time is exact.
        let (clock, time) = Clock::manual(START_MS);
        let member = Member::from_key_with(group(&community.manifest, "test-group"), clock);
        let period = member.parameters().round_period_ms;
        let (_pitcher, publication) = publishing(&dog, &member);
        let mut state = publication.state();
        let at = |round: u64| START_MS + i64::try_from(round * period).unwrap();

        // The first round comes at once, and each next one when the clock reaches its slot on
        // the grid, not before.
        for k in 0..ROUNDS {
            let emitted = dog
                .reach(&format!("round {k} emitted"), &mut state, |state| {
                    state.writes.rounds > k
                })
                .await;
            assert_eq!(emitted.status, PublicationStatus::Active, "{emitted:?}");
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
        assert_eq!(publication.state().now().status, PublicationStatus::Retired);
        // The next round falls due, and none comes.
        time.advance_ms(period);
        let retired = dog
            .settled("every write of the retired publication done", &mut state)
            .await;
        assert_eq!(retired.status, PublicationStatus::Retired, "{retired:?}");
        assert_eq!(retired.writes.rounds, ROUNDS, "{retired:?}");
        assert_eq!(retired.writes.launched, 3 * ROUNDS, "{retired:?}");
        assert_eq!(retired.next_due_ms, None, "{retired:?}");
        let more = dog
            .event(
                "a round after the settled publication's last",
                state.until(|state| state.writes.rounds > ROUNDS),
            )
            .await;
        assert_eq!(
            more,
            Err(Unreachable(retired)),
            "a settled publication emits no more rounds"
        );
    });
}

/// Also Step 7's test that a read is abandoned at its request deadline: each measures the other.
#[test]
fn a_read_ends_at_its_deadline_as_system_clock_rounds_come_one_period_apart() {
    watched(|dog| async move {
        const PERIODS: u64 = 10;
        // The yardstick: a read of a Dropspot that never answers ends at its deadline, ten round
        // periods on the runtime's timer.
        let manifest = silent(1, |settings| {
            settings.community.request_deadline_ms = PERIODS * settings.community.round_period_ms
        });
        // A member on the system clock, as every application's runs.
        let [member] = members(&manifest);
        let (_pitcher, publication) = publishing(&dog, &member);
        let mut state = publication.state();
        let before = dog
            .reach("the first round", &mut state, |state| {
                state.writes.rounds >= 1
            })
            .await;

        let read = dog
            .event(
                "a read that only its deadline ends",
                DropspotReader::new(&manifest).read(0),
            )
            .await;
        assert!(matches!(read, Err(RequestError::Deadline)), "{read:?}");
        let after = state.now();
        // About one round each period the read lasted: fewer if the portal clock runs slow or
        // the emitter misses its slots, more if rounds come early.
        let rounds = after.writes.rounds - before.writes.rounds;
        assert!(
            (PERIODS / 2..=2 * PERIODS).contains(&rounds),
            "{rounds} rounds in {PERIODS} round periods: {before:?}, then {after:?}"
        );
    });
}

#[test]
fn at_most_max_active_publications_are_active() {
    watched(|_| async {
        let community = deploy(2, |settings| settings.lifecycle.max_active_publications = 2);
        let [member] = members(&community.manifest);
        let pitcher = member.pitcher(&[loopback()]).unwrap();
        let addresses = pitcher.local_addresses().to_vec();

        let first = pitcher.publish(addresses.clone()).unwrap();
        let _second = pitcher.publish(addresses.clone()).unwrap();
        let refused = pitcher.publish(addresses.clone()).unwrap_err();
        assert_eq!(refused.failure(), Failure::CapacityExceeded);

        drop(first);
        pitcher.publish(addresses).unwrap();
    });
}

/// Also Step 10's: a pitcher lists only addresses where it receives inbound UDP.
#[test]
fn a_publication_ends_with_its_pitcher() {
    watched(|dog| async move {
        let community = deploy(2, |settings| settings.lifecycle.max_active_publications = 1);
        let [member] = members(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &member);
        let mut state = publication.state();
        dog.reach("the first round", &mut state, |state| {
            state.writes.rounds >= 1
        })
        .await;

        // Its sockets close, so its windows seal addresses nothing reads.
        drop(pitcher);
        assert_eq!(publication.state().now().status, PublicationStatus::Retired);
        let retired = dog
            .settled("every write of the publication done", &mut state)
            .await;
        assert_eq!(retired.status, PublicationStatus::Retired, "{retired:?}");
        assert_eq!(retired.next_due_ms, None, "{retired:?}");

        // Its place is free while its holder still holds it.
        let _next = publishing(&dog, &member);
        drop(publication);
    });
}

#[test]
fn a_publication_seals_only_literal_addresses_that_fit() {
    watched(|_| async {
        let community = deploy(2, |settings| settings.community.window_rounds = 40);
        let [member] = members(&community.manifest);
        let pitcher = member.pitcher(&[loopback()]).unwrap();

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
    });
}
