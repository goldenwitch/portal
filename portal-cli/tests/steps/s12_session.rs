//! Step 12: Session

use std::{collections::HashSet, sync::Arc};

use portal::{OsEntropy, bytes::Bytes, core::session::SessionKey, http, quinn};

use crate::support::{
    network::{both, deploy, portals, publishing},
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
            Some(catching.public_keys())
        );
        assert_eq!(pitching.open_hello(pitched_two.pins(), &hello), None);
        // Sent back to the end that made it, it joins nothing.
        assert_eq!(catching.open_hello(one.pins(), &hello), None);
    });
}

#[test]
fn a_tunnel_without_the_sessions_request_is_closed() {
    watched(|dog| async move {
        let community = deploy(4, |settings| {
            settings.lifecycle.handshake_budget_seconds = 2
        });
        let [member, other] = portals(&community.manifest);
        // One end of a session, which finds no peer here: the other member only catches.
        let session = member.connect(both()).unwrap();
        dog.show("the session's end", session.state());
        let catcher = other.catcher();
        dog.show("the catcher", catcher.state());
        let closed_by_pitcher = |closed: quinn::ConnectionError| {
            assert!(
                matches!(closed, quinn::ConnectionError::ApplicationClosed(_)),
                "{closed:?}"
            );
        };

        // A request other than the session's.
        let tunnel = dog
            .event("a tunnel to the session's pitcher", catcher.catch())
            .await
            .unwrap();
        let request = http::Request::builder()
            .method("GET")
            .uri("https://portal/")
            .body(())
            .unwrap();
        let _ = tunnel.sender().send_request(request).await;
        closed_by_pitcher(
            dog.event(
                "the tunnel with another request closed",
                tunnel.quic().closed(),
            )
            .await,
        );

        // No request within the handshake budget.
        let tunnel = dog
            .event("a second tunnel to the session's pitcher", catcher.catch())
            .await
            .unwrap();
        closed_by_pitcher(
            dog.event("the tunnel with no request closed", tunnel.quic().closed())
                .await,
        );

        // The session's request and a `Hello` that joins the tunnel, and then no `Ack`: the
        // tunnel never comes to carry the session.
        let tunnel = dog
            .event("a third tunnel to the session's pitcher", catcher.catch())
            .await
            .unwrap();
        let request = http::Request::builder()
            .method("POST")
            .uri("https://portal/")
            .body(())
            .unwrap();
        let mut stream = tunnel.sender().send_request(request).await.unwrap();
        let answer = dog
            .event("the pitcher's answer", stream.recv_response())
            .await
            .unwrap();
        assert_eq!(answer.status(), http::StatusCode::OK);
        let key = SessionKey::generate(&member.parameters().protocol, &mut OsEntropy).unwrap();
        let hello = key.hello(tunnel.pins());
        let mut frame = (1 + hello.len() as u32).to_be_bytes().to_vec();
        frame.push(0);
        frame.extend_from_slice(&hello);
        stream.send_data(Bytes::from(frame)).await.unwrap();
        closed_by_pitcher(
            dog.event("the tunnel with no `Ack` closed", tunnel.quic().closed())
                .await,
        );
    });
}
