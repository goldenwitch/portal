//! Step 8: Open slots

use std::time::Duration;

use portal::{
    DropspotReader, DropspotWriter,
    bytes::Bytes,
    core::{parameters::Parameters, pitch},
};

use crate::support::network::{deploy, group, loopback, portals};

#[tokio::test(flavor = "multi_thread")]
async fn a_pitch_copied_to_another_dropspot_never_opens_there() {
    let community = deploy(2, |_| {});
    let [pitcher_key, member] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    publication.retire();

    let parameters = Parameters::of(&community.manifest);
    let reader = DropspotReader::new(&community.manifest);
    let read = reader.read(0).await.unwrap();
    let copied = read
        .chunks(parameters.slot_size_bytes)
        .find(|slot| pitch::open(member.group_key(), 0, slot, &parameters).is_ok())
        .expect("Dropspot 0 holds a pitch")
        .to_vec();

    // Anyone can write it to Dropspot 1, where it lands but never opens.
    let writer = DropspotWriter::new(&community.manifest);
    writer.write(1, Bytes::from(copied.clone())).await.unwrap();
    let landed = reader.read(1).await.unwrap();
    let slot = landed
        .chunks(parameters.slot_size_bytes)
        .find(|slot| *slot == copied)
        .expect("the copy landed");
    assert!(pitch::open(member.group_key(), 1, slot, &parameters).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn another_groups_catcher_opens_nothing() {
    let community = deploy(4, |_| {});
    let [pitcher_portal] = portals(&community.manifest, 1).try_into().unwrap();
    let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
    let _publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    let outsider = portal::Portal::from_key(group(&community.manifest, "other", 1).remove(0))
        .unwrap()
        .catcher();

    tokio::time::sleep(Duration::from_millis(1_000)).await;
    let telemetry = outsider.state().now().catch;
    assert!(telemetry.reads > 0, "{telemetry:?}");
    assert_eq!(telemetry.opened, 0);
    assert_eq!(telemetry.discoveries, 0);
    assert_eq!(pitcher.state().now().pitch.datagrams, 0);
}
