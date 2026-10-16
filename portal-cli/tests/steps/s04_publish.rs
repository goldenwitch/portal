//! Step 4: Publish

use std::{net::SocketAddr, time::Duration};

use portal::{Failure, PublicationPhase};

use crate::support::network::{deploy, loopback, portals};

#[tokio::test(flavor = "multi_thread")]
async fn a_publication_emits_one_round_every_round_period() {
    let community = deploy(4, |settings| {
        settings.community.dropspots_written_per_round = 3
    });
    let [portal] = portals(&community.manifest, 1).try_into().unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();

    tokio::time::sleep(Duration::from_millis(1_050)).await;
    let state = publication.state().now();
    let telemetry = state.writes;
    // Rounds start at once and follow every 100 ms.
    assert!((7..=12).contains(&telemetry.rounds), "{telemetry:?}");
    assert_eq!(telemetry.unwritten_rounds, 0);
    assert_eq!(telemetry.launched, 3 * telemetry.rounds);
    assert_eq!(state.phase, PublicationPhase::Active);

    publication.retire();
    assert_eq!(publication.state().now().phase, PublicationPhase::Retired);
    let retired = publication.state().now().writes.rounds;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(publication.state().now().writes.rounds, retired);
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
