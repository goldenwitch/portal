//! Step 7: Poll

use portal::{Clock, DropspotReader, Member, RequestError, manifest::Manifest};

use crate::support::{
    network::{deploy, echo, exchange, group, members, publishing, silent},
    watchdog::{WATCHDOG, watched},
};

#[test]
fn a_read_returns_every_slot_in_order() {
    watched(|dog| async move {
        let community = deploy(2, |_| {});
        let reader = DropspotReader::new(&community.manifest);
        for (y, dropspot) in community.dropspots.iter().enumerate() {
            let blob = dog
                .event(&format!("a read of Dropspot {y}"), reader.read(y as u16))
                .await
                .unwrap();
            assert_eq!(blob.len(), 8 * 4096);
            assert_eq!(blob, dropspot.snapshot());
        }
    });
}

#[test]
fn a_read_of_any_other_length_fails() {
    watched(|dog| async move {
        let community = deploy(2, |_| {});
        let mut larger = community.manifest.settings().clone();
        larger.community.slots_per_dropspot = 9;
        let reader = DropspotReader::new(&Manifest::new(larger).unwrap());
        let read = dog.event("a read of nine slots", reader.read(0)).await;
        assert!(matches!(read, Err(RequestError::Body)), "{read:?}");
    });
}

#[test]
fn a_poll_goes_out_every_round_period_whatever_its_reads_return() {
    watched(|dog| async move {
        const POLLS: u64 = 10;
        // Its Dropspots never answer, and no read is abandoned while the test runs, so every
        // read launched stays in flight.
        let manifest = silent(4, |settings| {
            settings.community.dropspots_read_per_poll = 3;
            settings.community.request_deadline_ms = 10 * WATCHDOG.as_millis() as u64;
        });
        // The portal clock moves only when the test moves it, so each poll's slot is exact.
        let (clock, time) = Clock::manual(0);
        let member = Member::from_key_with(group(&manifest, "test-group"), clock);
        let period = member.parameters().round_period_ms;
        let catcher = member.catcher();
        let mut state = dog.show("the catcher", catcher.state());

        // The first poll comes at once, and each next one when the clock reaches its slot,
        // while not one read of an earlier poll has returned.
        for k in 0..POLLS {
            let polled = dog
                .reach(&format!("poll {k} launched"), &mut state, |state| {
                    state.catch.launched > 3 * k
                })
                .await;
            assert_eq!(polled.catch.launched, 3 * (k + 1), "{polled:?}");
            assert_eq!(
                (polled.catch.reads, polled.catch.failed_reads),
                (0, 0),
                "{polled:?}"
            );
            if k + 1 < POLLS {
                time.advance_ms(period);
            }
        }
    });
}

#[test]
fn polling_does_not_depend_on_finding_anyone() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, catcher_portal] = members(&community.manifest);
        let (pitcher, _publication) = publishing(&dog, &pitcher_portal);
        let catcher = catcher_portal.catcher();
        let mut state = dog.show("the catcher", catcher.state());
        tokio::spawn(async move { echo(pitcher.accept().await.unwrap()).await });

        let tunnel = dog.event("a tunnel caught", catcher.catch()).await;
        let echoed = dog
            .event("the echo through the tunnel", exchange(&tunnel, "found"))
            .await;
        assert_eq!(echoed, b"/echo found");
        // Having found its peer, the catcher still reads.
        let found = state.now().catch.reads;
        dog.reach("a read after the catch", &mut state, |state| {
            state.catch.reads > found
        })
        .await;
    });
}
