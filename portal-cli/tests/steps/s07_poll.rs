//! Step 7: Poll

use std::time::{Duration, Instant};

use portal::{DropspotReader, RequestError, manifest::Manifest};

use crate::support::network::{RENDEZVOUS, deploy, echo, exchange, loopback, portals, settings};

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
    // Nothing serves this community's only Dropspot.
    let mut silent = settings(1, 9);
    silent.community.request_deadline_ms = 300;
    let reader = DropspotReader::new(&Manifest::new(silent).unwrap());
    let started = Instant::now();
    assert!(reader.read(0).await.is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn polling_does_not_depend_on_finding_anyone() {
    let community = deploy(4, |_| {});
    let [pitcher_portal, catcher_portal] = portals(&community.manifest, 2).try_into().unwrap();
    let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
    let _publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    let catcher = catcher_portal.catcher();
    tokio::spawn(async move { echo(pitcher.accept().await.unwrap()).await });

    let tunnel = tokio::time::timeout(RENDEZVOUS, catcher.catch())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exchange(&tunnel, "found").await, b"/echo found");
    let found = catcher.state().now().catch.reads;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(catcher.state().now().catch.reads > found);
}
