//! Step 12: Session

use std::{collections::HashSet, sync::Arc};

use portal::{OsEntropy, core::session::SessionKey};

use crate::support::{
    network::{deploy, portals, publishing},
    watchdog::watched,
};

#[test]
fn a_hello_joins_only_the_tunnel_whose_pins_it_signs() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, first_portal, second_portal] = portals(&community.manifest);
        let (pitcher, _publication) = publishing(&dog, &pitcher_portal);
        let pitcher = Arc::new(pitcher);

        let accepting = pitcher.clone();
        let served = tokio::spawn(async move {
            let first = accepting.accept().await.unwrap();
            (first, accepting.accept().await.unwrap())
        });
        let (first, second) = (first_portal.catcher(), second_portal.catcher());
        dog.show("the first catcher", first.state());
        dog.show("the second catcher", second.state());
        let (one, two) = dog
            .event("both catches", async {
                tokio::join!(first.catch(), second.catch())
            })
            .await;
        let (one, two) = (one.unwrap(), two.unwrap());
        let (pitched_one, pitched_two) = dog
            .event("the pitcher accepting both tunnels", served)
            .await
            .unwrap();
        // Each window answers one knock, so a window names its tunnel.
        let (pitched_one, pitched_two) = if pitched_one.window() == one.window() {
            (pitched_one, pitched_two)
        } else {
            (pitched_two, pitched_one)
        };

        // Both ends of a tunnel hold its two pins, and no pin serves two tunnels.
        assert_eq!(pitched_one.pins(), one.pins());
        assert_eq!(pitched_two.pins(), two.pins());
        let pins: HashSet<_> = [one.pins(), two.pins()]
            .into_iter()
            .flat_map(|pins| [pins.catcher, pins.pitcher])
            .collect();
        assert_eq!(pins.len(), 4);

        let protocol = &pitcher_portal.parameters().protocol;
        let catching = SessionKey::generate(protocol, &mut OsEntropy).unwrap();
        let pitching = SessionKey::generate(protocol, &mut OsEntropy).unwrap();
        // The catching end's `Hello` on the first tunnel names it at that tunnel's far end, and
        // on no other tunnel.
        let hello = catching.hello(one.pins());
        assert_eq!(
            pitching.open_hello(pitched_one.pins(), &hello),
            Some(*catching.public())
        );
        assert_eq!(pitching.open_hello(pitched_two.pins(), &hello), None);
        // Sent back to the end that made it, it joins nothing.
        assert_eq!(catching.open_hello(one.pins(), &hello), None);
    });
}
