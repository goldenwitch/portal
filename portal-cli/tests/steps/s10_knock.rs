//! Step 10: Knock

use std::time::Duration;

use portal::{Portal, quinn, transport::TunnelKey};

use crate::support::{
    network::{Discoveries, deploy, fence, group, knock, loopback, reply, send},
    watchdog::watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn the_pitcher_answers_nothing_but_a_valid_knock() {
    watched(
        "the_pitcher_answers_nothing_but_a_valid_knock",
        |dog| async move {
            let community = deploy(2, |_| {});
            let [pitcher_key, catcher_key] =
                group(&community.manifest, "members", 2).try_into().unwrap();
            let portal = Portal::from_key(pitcher_key).unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let address = pitcher.local_addresses()[0];
            let publication = pitcher.publish(vec![address]).unwrap();
            let mut state = publication.state();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &state);
            let mut discoveries = Discoveries::new(&community.manifest, &catcher_key, &publication);
            // A window's key is made with its first round, so the knock-sized datagram below is
            // checked against a live window's key, not judged for want of any window.
            dog.reach("a window open", &mut state, |state| {
                state.writes.rounds >= 1
            })
            .await;

            // One knock-sized datagram no window's key made, and four of other sizes, all from
            // one socket; the fence shows none of them was answered.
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
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_answers_one_knock() {
    watched("a_window_answers_one_knock", |dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_key, catcher_key] =
            group(&community.manifest, "members", 2).try_into().unwrap();
        let portal = Portal::from_key(pitcher_key).unwrap();
        let pitcher = portal.pitcher(&[loopback()]).unwrap();
        let address = pitcher.local_addresses()[0];
        let publication = pitcher.publish(vec![address]).unwrap();
        dog.show("the pitcher", &pitcher.state());
        dog.show("the publication", &publication.state());
        let mut discoveries = Discoveries::new(&community.manifest, &catcher_key, &publication);
        let discovery = discoveries.next(&dog).await;

        let (tunnel_key, knock_key, datagram) = knock(&discovery);
        let first = send(address, &datagram).await;
        let (reply, _) = reply(&dog, &first).await;
        let pin_p = knock_key
            .open_reply(tunnel_key.pin(), &reply)
            .expect("a valid reply");
        assert_ne!(&pin_p, tunnel_key.pin());

        // A recorded knock replayed later, or a fresh one for the same window, gets nothing.
        let later = send(address, &datagram).await;
        let (_, _, again) = knock(&discovery);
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
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copied_knock_that_arrives_first_spends_the_window_and_gains_nothing() {
    watched(
        "a_copied_knock_that_arrives_first_spends_the_window_and_gains_nothing",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_key, catcher_key] =
                group(&community.manifest, "members", 2).try_into().unwrap();
            let portal = Portal::from_key(pitcher_key).unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let address = pitcher.local_addresses()[0];
            let publication = pitcher.publish(vec![address]).unwrap();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &publication.state());
            let mut discoveries = Discoveries::new(&community.manifest, &catcher_key, &publication);
            let discovery = discoveries.next(&dog).await;
            let (catcher_key, knock_key, datagram) = knock(&discovery);

            // A copy sent first, from another source, is answered...
            let copier = send(address, &datagram).await;
            let (reply, _) = reply(&dog, &copier).await;
            let pin_p = knock_key
                .open_reply(catcher_key.pin(), &reply)
                .expect("a valid reply");
            // ...but its source does not hold the key behind the knock's pin, so its handshake
            // fails.
            let impostor = TunnelKey::generate().unwrap();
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
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_publications_windows_answer_no_knock() {
    watched(
        "a_retired_publications_windows_answer_no_knock",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_key, catcher_key] =
                group(&community.manifest, "members", 2).try_into().unwrap();
            let portal = Portal::from_key(pitcher_key).unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let address = pitcher.local_addresses()[0];
            let retired = pitcher.publish(vec![address]).unwrap();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the retired publication", &retired.state());
            let discovery = Discoveries::new(&community.manifest, &catcher_key, &retired)
                .next(&dog)
                .await;
            retired.retire();
            let publication = pitcher.publish(vec![address]).unwrap();
            dog.show("the publication", &publication.state());

            let (_, _, datagram) = knock(&discovery);
            let socket = send(address, &datagram).await;
            // A fresh window holds a pitch witnessed after a round of the new publication, so it
            // is the new publication's: the retired one witnessed its last round before that.
            let mut discoveries = Discoveries::new(&community.manifest, &catcher_key, &publication);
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
        },
    )
    .await;
}

// Windows routes all of 127.0.0.0/8 to itself but sends only from 127.0.0.1 there, so this
// loopback stand-in for a host with several addresses runs where loopback has them all.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_reply_leaves_from_the_knocked_address() {
    watched(
        "the_reply_leaves_from_the_knocked_address",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_key, catcher_key] =
                group(&community.manifest, "members", 2).try_into().unwrap();
            let portal = Portal::from_key(pitcher_key).unwrap();
            // Bound to every local address, published at one of them that is not the default
            // source.
            let pitcher = portal.pitcher(&["0.0.0.0:0".parse().unwrap()]).unwrap();
            let port = pitcher.local_addresses()[0].port();
            let knocked = std::net::SocketAddr::from(([127, 0, 0, 77], port));
            let publication = pitcher.publish(vec![knocked]).unwrap();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &publication.state());
            let discovery = Discoveries::new(&community.manifest, &catcher_key, &publication)
                .next(&dog)
                .await;

            let (tunnel_key, knock_key, datagram) = knock(&discovery);
            let socket = send(knocked, &datagram).await;
            let (reply, from) = reply(&dog, &socket).await;
            assert_eq!(from, knocked);
            assert!(knock_key.open_reply(tunnel_key.pin(), &reply).is_some());
        },
    )
    .await;
}
