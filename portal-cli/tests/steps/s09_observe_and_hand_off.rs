//! Step 9: Observe and hand off

use portal::Portal;

use crate::support::{
    network::{Discoveries, deploy, echo, exchange, group, knock, loopback, reply, send},
    watchdog::watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_discovery_carries_the_pitchers_addresses_and_its_window_key() {
    watched(
        "a_discovery_carries_the_pitchers_addresses_and_its_window_key",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_key, catcher_key] =
                group(&community.manifest, "members", 2).try_into().unwrap();
            let portal = Portal::from_key(pitcher_key).unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let addresses = pitcher.local_addresses().to_vec();
            let publication = pitcher.publish(addresses.clone()).unwrap();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &publication.state());

            let mut discoveries = Discoveries::new(&community.manifest, &catcher_key, &publication);
            let discovery = discoveries.next(&dog).await;
            assert_eq!(discovery.addresses, addresses);
            // Only the window's key makes a knock the pitcher answers.
            let (tunnel_key, knock_key, datagram) = knock(&discovery);
            let socket = send(addresses[0], &datagram).await;
            let (reply, _) = reply(&dog, &socket).await;
            assert!(knock_key.open_reply(tunnel_key.pin(), &reply).is_some());
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_pitcher_is_discovered_again_on_its_new_axis() {
    watched(
        "a_restarted_pitcher_is_discovered_again_on_its_new_axis",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_key, catcher_key] =
                group(&community.manifest, "members", 2).try_into().unwrap();
            let pitcher_portal = Portal::from_key(pitcher_key).unwrap();
            let catcher_portal = Portal::from_key(catcher_key).unwrap();
            let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
            dog.show("the pitcher", &pitcher.state());

            // The first publication leaves its pitches in the Dropspots, then ends for good.
            let first = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let mut state = first.state();
            dog.show("the first publication", &state);
            dog.reach(
                "the first publication's pitches stored",
                &mut state,
                |state| state.writes.stored >= 12,
            )
            .await;
            first.retire();
            dog.settled("the first publication's writes", &mut state)
                .await;
            let second = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            dog.show("the second publication", &second.state());

            let catcher = catcher_portal.catcher();
            dog.show("the catcher", &catcher.state());
            tokio::spawn(async move { echo(pitcher.accept().await.unwrap()).await });
            let tunnel = dog
                .event("a tunnel to the second publication", catcher.catch())
                .await
                .unwrap();
            assert_eq!(
                dog.event("the echo", exchange(&tunnel, "again")).await,
                b"/echo again"
            );
        },
    )
    .await;
}
