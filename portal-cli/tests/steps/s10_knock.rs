//! Step 10: Knock

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use portal::{
    Failure, OsEntropy, core::publication::Publication as Rounds, quinn, transport::TunnelKey,
};

use crate::support::{
    network::{Discoveries, deploy, emitting, fence, portals, publishing, reply, send},
    watchdog::watched,
};

#[test]
fn the_pitcher_answers_nothing_but_a_valid_knock() {
    watched(|dog| async move {
        let community = deploy(2, |_| {});
        let [portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        // A window's key is made with its first round, so the knock-sized datagram below is
        // checked against a live window's key, not judged for want of any window.
        dog.reach("a window open", &mut publication.state(), |state| {
            state.writes.rounds >= 1
        })
        .await;

        // One knock-sized datagram no window's key made, and four of other sizes, all from one
        // socket; the fence shows none of them was answered.
        let socket = send(address, &[0; 64]).await;
        for datagram in [vec![7; 63], vec![7; 65], vec![1], vec![0x5a; 1200]] {
            socket.send_to(&datagram, address).await.unwrap();
        }
        fence(&dog, &socket, address, &mut discoveries).await;

        let pitch = dog
            .reach("every datagram judged", &mut pitcher.state(), |state| {
                state.pitch.datagrams >= 6
            })
            .await
            .pitch;
        assert_eq!(pitch.datagrams, 6);
        assert_eq!(pitch.malformed, 4);
        assert_eq!(pitch.unkeyed, 1);
        assert_eq!(pitch.rejected(), 5);
        // The fence's knock.
        assert_eq!(pitch.answered, 1);
    });
}

#[test]
fn a_window_answers_one_knock() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        let discovery = discoveries.next(&dog).await;

        let (tunnel_key, knock_key, datagram) = discoveries.knock(&discovery);
        let first = send(address, &datagram).await;
        let (reply, _) = reply(&dog, "a reply", &first).await;
        let pin_p = knock_key
            .open_reply(tunnel_key.pin(), &reply)
            .expect("a valid reply");
        assert_ne!(&pin_p, tunnel_key.pin());

        // A recorded knock replayed later, or a fresh one for the same window, gets nothing.
        let later = send(address, &datagram).await;
        let (_, _, again) = discoveries.knock(&discovery);
        later.send_to(&again, address).await.unwrap();
        fence(&dog, &later, address, &mut discoveries).await;

        let pitch = dog
            .reach("every knock judged", &mut pitcher.state(), |state| {
                state.pitch.datagrams >= 4
            })
            .await
            .pitch;
        assert_eq!(pitch.spent, 2);
        // The first knock and the fence's.
        assert_eq!(pitch.answered, 2);
        assert_eq!(pitch.datagrams, 4);
    });
}

#[test]
fn a_copied_knock_that_arrives_first_spends_the_window_and_gains_nothing() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        let discovery = discoveries.next(&dog).await;
        let (catcher_key, knock_key, datagram) = discoveries.knock(&discovery);

        // A copy sent first, from another source, is answered...
        let copier = send(address, &datagram).await;
        let (reply, _) = reply(&dog, "a reply", &copier).await;
        let pin_p = knock_key
            .open_reply(catcher_key.pin(), &reply)
            .expect("a valid reply");
        // ...but its source does not hold the key behind the knock's pin, so its handshake
        // fails.
        let impostor = TunnelKey::generate(community.manifest.protocol().pin).unwrap();
        let (config, _) = impostor.dial_config(pin_p, Duration::from_secs(5));
        let endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            None,
            copier.into_std().unwrap(),
            std::sync::Arc::new(quinn::TokioRuntime),
        )
        .unwrap();
        let handshake = endpoint
            .connect_with(config, address, &address.ip().to_string())
            .unwrap();
        // TLS 1.3 lets a client finish before the server checks its key, so the impostor may
        // think it is connected until the pitcher closes the connection.
        if let Ok(connection) = dog.event("the impostor's handshake", handshake).await {
            let reason = dog
                .event(
                    "the pitcher closing the impostor's connection",
                    connection.closed(),
                )
                .await;
            assert!(
                !matches!(reason, quinn::ConnectionError::TimedOut),
                "the pitcher closed the impostor's connection, not its idle timeout: {reason}"
            );
        }
        let pitch = dog
            .reach(
                "the impostor's handshake refused",
                &mut pitcher.state(),
                |state| state.pitch.unauthorized_handshakes >= 1,
            )
            .await
            .pitch;
        assert_eq!(pitch.unauthorized_handshakes, 1);
        assert_eq!(pitch.failed_handshakes, 1);

        // The window is spent: the catcher's own knock gets nothing.
        let own = send(address, &datagram).await;
        fence(&dog, &own, address, &mut discoveries).await;
        let pitch = dog
            .reach(
                "the catcher's own knock judged",
                &mut pitcher.state(),
                |state| state.pitch.spent >= 1,
            )
            .await
            .pitch;
        assert_eq!(pitch.spent, 1);
        // The copy and the fence's knock.
        assert_eq!(pitch.answered, 2);
        assert_eq!((pitch.tunnels, pitch.failed_handshakes), (0, 1));
    });
}

#[test]
fn a_retired_publications_windows_answer_no_knock() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        let (pitcher, retired) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &retired);
        let discovery = discoveries.next(&dog).await;
        retired.retire();
        let publication = pitcher.publish(vec![address]).unwrap();
        dog.show("the new publication", publication.state());

        let (_, _, datagram) = discoveries.knock(&discovery);
        let socket = send(address, &datagram).await;
        // A fresh window holds a pitch witnessed after a round of the new publication, so it is
        // the new publication's: the retired one witnessed its last round before that.
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        fence(&dog, &socket, address, &mut discoveries).await;

        let pitch = dog
            .reach("both knocks judged", &mut pitcher.state(), |state| {
                state.pitch.datagrams >= 2
            })
            .await
            .pitch;
        assert_eq!(pitch.unkeyed, 1);
        assert_eq!(pitch.rejected(), 1);
        // The fence's knock.
        assert_eq!(pitch.answered, 1);
    });
}

// Windows routes all of 127.0.0.0/8 to itself but sends only from 127.0.0.1 there, and macOS
// gives loopback only 127.0.0.1, so this loopback stand-in for a host with several addresses
// runs on Linux, where loopback has them all.
#[cfg(target_os = "linux")]
#[test]
fn the_reply_leaves_from_the_knocked_address() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        // Bound to every local address, published at one of them that is not the default
        // source.
        let pitcher = portal.pitcher(&["0.0.0.0:0".parse().unwrap()]).unwrap();
        let port = pitcher.local_addresses()[0].port();
        let knocked = std::net::SocketAddr::from(([127, 0, 0, 77], port));
        let publication = pitcher.publish(vec![knocked]).unwrap();
        dog.show("the pitcher", pitcher.state());
        dog.show("the publication", publication.state());
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        let discovery = discoveries.next(&dog).await;

        let (tunnel_key, knock_key, datagram) = discoveries.knock(&discovery);
        let socket = send(knocked, &datagram).await;
        let (reply, from) = reply(&dog, "a reply", &socket).await;
        assert_eq!(from, knocked);
        assert!(knock_key.open_reply(tunnel_key.pin(), &reply).is_some());
    });
}

#[test]
fn a_knock_that_cannot_be_sent_is_counted_and_fails() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        // A pitcher by hand whose one address is the limited broadcast address, to which a socket
        // that may not broadcast cannot send.
        let address = SocketAddr::from((Ipv4Addr::BROADCAST, 9));
        let rounds = Rounds::new(*portal.parameters(), vec![address], &mut OsEntropy).unwrap();
        let emitting = emitting(&portal, Arc::new(Mutex::new(rounds)));
        let catcher = portal.catcher();
        let mut state = dog.show("the catcher", catcher.state());

        let failed = tokio::select! {
            caught = catcher.catch() => panic!(
                "the catch ended: {:?}",
                caught.map(|tunnel| tunnel.window())
            ),
            failed = dog.reach(
                "a knock that could not be sent",
                &mut state,
                |state| state.catch.failed_knocks >= 1,
            ) => failed.catch,
        };
        assert_eq!(failed.knocks, 0, "{failed:?}");
        assert_eq!(
            dog.event("the catcher's failure", state.wait_for_failure())
                .await,
            Ok(Failure::InvalidState)
        );
        emitting.abort();
    });
}
