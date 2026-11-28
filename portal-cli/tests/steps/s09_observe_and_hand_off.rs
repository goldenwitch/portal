// SPDX-License-Identifier: BUSL-1.1
//! Step 9: Observe and hand off

use crate::support::{
    network::{Discoveries, deploy, echo, exchange, members, publishing, reply, send},
    watchdog::watched,
};

#[test]
fn a_discovery_carries_the_pitchers_addresses_and_its_window_key() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [member] = members(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &member);
        let addresses = pitcher.local_addresses();

        let mut discoveries = Discoveries::new(&community.manifest, member.key(), &publication);
        let discovery = discoveries.next(&dog).await;
        assert_eq!(discovery.addresses, addresses);
        // Only the window's key makes a knock the pitcher answers.
        let (tunnel_key, knock_key, datagram) = discoveries.knock(&discovery);
        let socket = send(addresses[0], &datagram).await;
        let (reply, _) = reply(&dog, "a reply", &socket).await;
        assert!(knock_key.open_reply(tunnel_key.pin(), &reply).is_some());
    });
}

#[test]
fn a_restarted_pitcher_is_discovered_again_on_its_new_axis() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, catcher_portal] = members(&community.manifest);

        // The first publication leaves its pitches in the Dropspots, then ends for good.
        let (pitcher, first) = publishing(&dog, &pitcher_portal);
        let mut state = first.state();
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
        dog.show("the second publication", second.state());

        let catcher = catcher_portal.catcher();
        dog.show("the catcher", catcher.state());
        tokio::spawn(async move { echo(pitcher.accept().await.unwrap()).await });
        let tunnel = dog
            .event("a tunnel to the second publication", catcher.catch())
            .await;
        assert_eq!(
            dog.event("the echo", exchange(&tunnel, "again")).await,
            b"/echo again"
        );
    });
}
