//! Step 9: Observe and hand off

use std::time::Duration;

use crate::support::network::{
    RENDEZVOUS, deploy, discover, echo, exchange, group, knock, loopback, send_and_listen,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_discovery_carries_the_pitchers_addresses_and_its_window_key() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let addresses = pitcher.local_addresses().to_vec();
    let _publication = pitcher.publish(addresses.clone()).unwrap();

    let discovery = discover(&community.manifest, &catcher_key).await;
    assert_eq!(discovery.addresses, addresses);
    // Only the window's key makes a knock the pitcher answers.
    let (tunnel_key, knock_key, datagram) = knock(&discovery);
    let (_, reply) = send_and_listen(addresses[0], &datagram, Duration::from_secs(2)).await;
    let reply = reply.expect("the pitcher answers a knock under the window's key");
    assert!(knock_key.open_reply(tunnel_key.pin(), &reply).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_pitcher_is_discovered_again_on_its_new_axis() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let pitcher_portal = portal::Portal::from_key(pitcher_key).unwrap();
    let catcher_portal = portal::Portal::from_key(catcher_key).unwrap();
    let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();

    let first = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    first.retire();
    let _second = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();

    let catcher = catcher_portal.catcher();
    tokio::spawn(async move { echo(pitcher.accept().await.unwrap()).await });
    let tunnel = tokio::time::timeout(RENDEZVOUS, catcher.catch())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exchange(&tunnel, "again").await, b"/echo again");
}
