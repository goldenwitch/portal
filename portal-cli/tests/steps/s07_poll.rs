//! Step 7: Poll

use portal::{DropspotReader, RequestError, manifest::Manifest};

use crate::support::{
    network::{deploy, echo, exchange, loopback, portals, silent},
    watchdog::watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_read_returns_every_slot_in_order() {
    let community = deploy(2, |_| {});
    let reader = DropspotReader::new(&community.manifest);
    for (y, dropspot) in community.dropspots.iter().enumerate() {
        let blob = reader.read(y as u16).await.unwrap();
        assert_eq!(blob.len(), 8 * 4096);
        assert_eq!(blob, dropspot.slots().snapshot());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_any_other_length_fails() {
    let community = deploy(2, |_| {});
    let mut larger = community.manifest.settings().clone();
    larger.community.slots_per_dropspot = 9;
    let reader = DropspotReader::new(&Manifest::new(larger).unwrap());
    assert!(matches!(reader.read(0).await, Err(RequestError::Body)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_is_abandoned_after_the_request_deadline() {
    watched(
        "a_read_is_abandoned_after_the_request_deadline",
        |dog| async move {
            // The only Dropspot is a socket that never answers, so only the deadline ends a read.
            let manifest = silent(1, |settings| settings.community.request_deadline_ms = 300);
            let reader = DropspotReader::new(&manifest);
            let read = dog
                .event("a read of a Dropspot that never answers", reader.read(0))
                .await;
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
