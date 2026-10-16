//! Step 7: Poll

use portal::{DropspotReader, RequestError, manifest::Manifest};

use crate::support::{
    network::{deploy, echo, exchange, loopback, portals, silent},
    watchdog::watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_read_returns_every_slot_in_order() {
    watched("a_read_returns_every_slot_in_order", |dog| async move {
        let community = deploy(2, |_| {});
        let reader = DropspotReader::new(&community.manifest);
        for (y, dropspot) in community.dropspots.iter().enumerate() {
            let blob = dog
                .event(&format!("a read of Dropspot {y}"), reader.read(y as u16))
                .await
                .unwrap();
            assert_eq!(blob.len(), 8 * 4096);
            assert_eq!(blob, dropspot.slots().snapshot());
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_any_other_length_fails() {
    watched("a_read_of_any_other_length_fails", |dog| async move {
        let community = deploy(2, |_| {});
        let mut larger = community.manifest.settings().clone();
        larger.community.slots_per_dropspot = 9;
        let reader = DropspotReader::new(&Manifest::new(larger).unwrap());
        let read = dog.event("a read of nine slots", reader.read(0)).await;
        assert!(matches!(read, Err(RequestError::Body)), "{read:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_is_abandoned_after_the_request_deadline() {
    watched(
        "a_read_is_abandoned_after_the_request_deadline",
        |dog| async move {
            // The only Dropspot is a socket that never answers, so only the deadline ends a read:
            // three round periods, on the runtime's timer.
            let manifest = silent(1, |settings| settings.community.request_deadline_ms = 300);
            // The yardstick: a publication's rounds come a round period apart on the portal
            // clock, which the deadline does not use.
            let [portal] = portals(&manifest, 1).try_into().unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let mut rounds = publication.state();
            dog.show("the yardstick publication", &rounds);
            let started = dog
                .reach("the yardstick's first round", &mut rounds, |state| {
                    state.writes.rounds >= 1
                })
                .await;
            let bound = started.writes.rounds + 15;

            let reader = DropspotReader::new(&manifest);
            let read = dog.event("a read of a Dropspot that never answers", reader.read(0));
            let late = dog.reach("fifteen rounds into the read", &mut rounds, |state| {
                state.writes.rounds >= bound
            });
            let read = tokio::select! {
                biased;
                read = read => read,
                late = late => panic!("the read outlasted fifteen round periods: {late:?}"),
            };
            assert!(matches!(read, Err(RequestError::Deadline)), "{read:?}");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn polling_does_not_depend_on_finding_anyone() {
    watched(
        "polling_does_not_depend_on_finding_anyone",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_portal, catcher_portal] =
                portals(&community.manifest, 2).try_into().unwrap();
            let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
            let _publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let catcher = catcher_portal.catcher();
            let mut state = catcher.state();
            dog.show("the catcher", &state);
            dog.show("the pitcher", &pitcher.state());
            tokio::spawn(async move { echo(pitcher.accept().await.unwrap()).await });

            let tunnel = dog.event("a tunnel caught", catcher.catch()).await.unwrap();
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
        },
    )
    .await;
}
