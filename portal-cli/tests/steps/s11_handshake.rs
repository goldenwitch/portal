//! Step 11: Handshake

use std::{net::SocketAddr, sync::Arc, time::Duration};

use portal::{
    Failure, PitchTelemetry, Pitcher, Portal, PublicationPhase, core::knock::Pin, quinn,
    quinn::rustls::pki_types::CertificateDer, transport::TunnelKey,
};
use tokio::{
    net::UdpSocket,
    sync::{oneshot, watch},
};

use crate::support::{
    network::{
        Discoveries, deploy, echo, exchange, fence, group, knock, loopback, portals, reply, send,
    },
    watchdog::{Dog, watched},
};

fn peer_key(connection: &quinn::Connection) -> Vec<u8> {
    let identity = connection.peer_identity().expect("a peer key");
    let keys = identity
        .downcast::<Vec<CertificateDer<'static>>>()
        .expect("raw public keys");
    keys[0].to_vec()
}

/// A knock for a fresh window that the pitcher at `address` answered, while it is the only
/// datagram reaching it: the socket it went from, the catcher's tunnel key, and the pitcher's pin
/// from the reply. The test community's windows answer a knock for as long as the test may run,
/// so a fresh window's knock is answered, and its verdict is published before the reply leaves.
async fn answered_knock(
    dog: &Dog,
    pitcher: &Pitcher,
    address: SocketAddr,
    discoveries: &mut Discoveries,
) -> (UdpSocket, TunnelKey, Pin) {
    let mut state = pitcher.state();
    let window = discoveries.fresh(dog).await;
    let (tunnel_key, knock_key, datagram) = knock(&window);
    let before = state.now().pitch;
    let socket = send(address, &datagram).await;
    let judged = dog
        .reach("the knock judged", &mut state, |state| {
            state.pitch.datagrams > before.datagrams
        })
        .await
        .pitch;
    assert_eq!(judged.answered, before.answered + 1, "{judged:?}");
    let (reply, _) = reply(dog, &socket).await;
    let pin_p = knock_key
        .open_reply(tunnel_key.pin(), &reply)
        .expect("a valid reply");
    (socket, tunnel_key, pin_p)
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_tunnels_hold_distinct_keys_each_from_its_own_knock() {
    watched(
        "concurrent_tunnels_hold_distinct_keys_each_from_its_own_knock",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_portal, first_portal, second_portal] =
                portals(&community.manifest, 3).try_into().unwrap();
            let pitcher = Arc::new(pitcher_portal.pitcher(&[loopback()]).unwrap());
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &publication.state());

            let accepting = pitcher.clone();
            let served = tokio::spawn(async move {
                let first = accepting.accept().await.unwrap();
                let second = accepting.accept().await.unwrap();
                let keys = (peer_key(first.quic()), peer_key(second.quic()));
                tokio::spawn(echo(first));
                tokio::spawn(echo(second));
                keys
            });
            let (first, second) = (first_portal.catcher(), second_portal.catcher());
            dog.show("the first catcher", &first.state());
            dog.show("the second catcher", &second.state());
            let (one, two) = dog
                .event("both catches", async {
                    tokio::join!(first.catch(), second.catch())
                })
                .await;
            let (one, two) = (one.unwrap(), two.unwrap());
            assert_ne!(one.window(), two.window(), "each window answers one knock");
            assert_eq!(
                dog.event("an exchange on the first tunnel", exchange(&one, "one"))
                    .await,
                b"/echo one"
            );
            assert_eq!(
                dog.event("an exchange on the second tunnel", exchange(&two, "two"))
                    .await,
                b"/echo two"
            );

            let (catcher_keys, pitcher_keys) = (
                dog.event("the pitcher accepting both tunnels", served)
                    .await
                    .unwrap(),
                (peer_key(one.quic()), peer_key(two.quic())),
            );
            assert_ne!(catcher_keys.0, catcher_keys.1);
            assert_ne!(pitcher_keys.0, pitcher_keys.1);
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn quic_from_a_source_no_knock_admitted_gets_no_packet() {
    watched(
        "quic_from_a_source_no_knock_admitted_gets_no_packet",
        |dog| async move {
            let community = deploy(2, |_| {});
            let [pitcher_portal] = portals(&community.manifest, 1).try_into().unwrap();
            let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
            let address = pitcher.local_addresses()[0];
            let publication = pitcher.publish(vec![address]).unwrap();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &publication.state());

            // A relay between a QUIC client and the pitcher: it forwards the client's datagrams
            // from `back`, and counts what the pitcher sends back there, until it is stopped.
            let front = UdpSocket::bind(loopback()).await.unwrap();
            let back = UdpSocket::bind(loopback()).await.unwrap();
            let relay = front.local_addr().unwrap();
            let (forwarded, mut forwarding) = watch::channel(0_u64);
            let (stop, mut stopped) = oneshot::channel::<()>();
            let relayed = tokio::spawn(async move {
                let (mut forward, mut backward) = ([0; 2048], [0; 2048]);
                let mut returned = 0_u64;
                loop {
                    tokio::select! {
                        _ = &mut stopped => return (back, *forwarded.borrow(), returned),
                        Ok((length, _)) = front.recv_from(&mut forward) => {
                            back.send_to(&forward[..length], address).await.unwrap();
                            forwarded.send_modify(|count| *count += 1);
                        }
                        Ok(_) = back.recv_from(&mut backward) => returned += 1,
                    }
                }
            });

            let key = TunnelKey::generate().unwrap();
            let (config, _) = key.dial_config([0; 32], Duration::from_secs(5));
            let endpoint = quinn::Endpoint::client(loopback()).unwrap();
            let dial = endpoint.connect_with(config, relay, "127.0.0.1").unwrap();
            dog.event(
                "the relay forwarding the dial's first datagram",
                forwarding.wait_for(|count| *count >= 1),
            )
            .await
            .expect("the relay runs until it is stopped");
            stop.send(()).unwrap();
            let (back, forwarded, returned) =
                dog.event("the relay stopping", relayed).await.unwrap();
            drop(dial);
            drop(endpoint);

            // Every relayed datagram was judged as a candidate knock, so QUIC never saw one.
            let pitch = dog
                .reach(
                    "every relayed datagram judged",
                    &mut pitcher.state(),
                    |state| state.pitch.datagrams >= forwarded,
                )
                .await
                .pitch;
            assert_eq!(pitch.datagrams, forwarded);
            assert_eq!(pitch.malformed, forwarded);
            assert_eq!(pitch.answered, 0);
            assert_eq!(pitch.ignored_handshakes, 0);
            assert_eq!(pitch.failed_handshakes, 0);
            assert_eq!(pitch.tunnels, 0);

            // Nothing reached the relay while it ran, and nothing reached `back` after it.
            assert_eq!(returned, 0, "the pitcher sent a packet");
            let mut discoveries =
                Discoveries::new(&community.manifest, pitcher_portal.key(), &publication);
            fence(&dog, &back, address, &mut discoveries).await;
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_admission_admits_one_handshake_under_the_pinned_keys() {
    watched(
        "one_admission_admits_one_handshake_under_the_pinned_keys",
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
            let (socket, tunnel_key, pin_p) =
                answered_knock(&dog, &pitcher, address, &mut discoveries).await;
            let endpoint = quinn::Endpoint::new(
                quinn::EndpointConfig::default(),
                None,
                socket.into_std().unwrap(),
                Arc::new(quinn::TokioRuntime),
            )
            .unwrap();

            // A dial that expects another pin fails, and spends the admission's one handshake.
            let (wrong, check) = tunnel_key.dial_config([9; 32], Duration::from_secs(5));
            let failed = dog
                .event(
                    "the dial that expects another pin",
                    endpoint
                        .connect_with(wrong, address, &address.ip().to_string())
                        .unwrap(),
                )
                .await;
            assert!(failed.is_err());
            assert!(check.mismatched());
            let spent = dog
                .reach(
                    "the pitcher's side of the failed handshake",
                    &mut pitcher.state(),
                    |state| state.pitch.failed_handshakes >= 1,
                )
                .await
                .pitch;
            // While the source is still admitted for the failed handshake's closing packets, a
            // second handshake is ignored; after, its datagrams are judged as knocks. Neither
            // sends anything.
            let unanswered = |pitch: &PitchTelemetry| pitch.ignored_handshakes + pitch.malformed;
            let before = unanswered(&spent);

            let (right, _) = tunnel_key.dial_config(pin_p, Duration::from_secs(5));
            let second = tokio::spawn(
                endpoint
                    .connect_with(right, address, &address.ip().to_string())
                    .unwrap(),
            );
            let pitch = dog
                .reach(
                    "the second handshake on one admission turned away",
                    &mut pitcher.state(),
                    |state| unanswered(&state.pitch) > before,
                )
                .await
                .pitch;
            // Final: one knock was answered and its handshake failed, so no tunnel can follow.
            assert_eq!(pitch.answered, 1);
            assert_eq!(pitch.failed_handshakes, 1);
            assert_eq!(pitch.tunnels, 0);
            second.abort();
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retirement_ends_publishing_but_a_completed_tunnel_keeps_working() {
    watched(
        "retirement_ends_publishing_but_a_completed_tunnel_keeps_working",
        |dog| async move {
            let community = deploy(4, |_| {});
            let [pitcher_portal, catcher_portal, late_portal] =
                portals(&community.manifest, 3).try_into().unwrap();
            let pitcher = Arc::new(pitcher_portal.pitcher(&[loopback()]).unwrap());
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let catcher = catcher_portal.catcher();
            dog.show("the pitcher", &pitcher.state());
            dog.show("the publication", &publication.state());
            dog.show("the first catcher", &catcher.state());
            let accepting = pitcher.clone();
            tokio::spawn(async move { echo(accepting.accept().await.unwrap()).await });
            let tunnel = dog.event("the first catch", catcher.catch()).await.unwrap();
            // The pitcher's side of the handshake completes a moment after the catcher's.
            dog.reach(
                "the pitcher's side of the tunnel",
                &mut pitcher.state(),
                |state| state.pitch.tunnels >= 1,
            )
            .await;

            // A knock task already sending when `catch` returned still counts its knock, so the
            // first catcher's knocks are read once it has stopped, and each has its verdict
            // before the counts below are taken.
            let mut first = catcher.state();
            drop(catcher);
            let knocks = dog
                .settled("the first catcher stopped", &mut first)
                .await
                .catch
                .knocks;
            dog.reach(
                "every knock of the first catcher judged",
                &mut pitcher.state(),
                |state| state.pitch.datagrams >= knocks,
            )
            .await;

            pitcher_portal.retire();
            assert_eq!(publication.state().now().phase, PublicationPhase::Retired);
            assert_eq!(
                pitcher
                    .publish(pitcher.local_addresses().to_vec())
                    .unwrap_err()
                    .failure(),
                Failure::PublicationInactive
            );
            assert_eq!(
                dog.event(
                    "an exchange on the completed tunnel",
                    exchange(&tunnel, "still here")
                )
                .await,
                b"/echo still here"
            );
            let retired = pitcher.state().now().pitch;

            // A catcher that observes the retired windows from lingering pitches knocks them,
            // and gets no answer.
            let late = late_portal.catcher();
            let mut late_state = late.state();
            dog.show("the late catcher", &late_state);
            let knocked = tokio::select! {
                caught = late.catch() => match caught {
                    Ok(tunnel) => panic!(
                        "a retired window yielded a tunnel to {}",
                        tunnel.remote_address()
                    ),
                    Err(error) => panic!("the late catch ended: {error}"),
                },
                knocked = dog.reach(
                    "the late catcher's first knock",
                    &mut late_state,
                    |state| state.catch.knocks >= 1,
                ) => knocked.catch.knocks,
            };
            let pitch = dog
                .reach(
                    "the late catcher's knocks judged",
                    &mut pitcher.state(),
                    |state| state.pitch.datagrams >= retired.datagrams + knocked,
                )
                .await
                .pitch;
            assert_eq!(pitch.answered, retired.answered);
            assert!(
                pitch.unkeyed >= retired.unkeyed + knocked,
                "{pitch:?}, {retired:?}"
            );
            assert_eq!(late_state.now().catch.answered, 0);
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_knock_from_a_retired_portal_is_never_answered() {
    watched(
        "a_knock_from_a_retired_portal_is_never_answered",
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
            // A fresh window, so retirement, not its knock lifetime, is what ends it.
            let discovery = Discoveries::new(&community.manifest, &catcher_key, &publication)
                .fresh(&dog)
                .await;
            portal.retire();

            // No live window is left to fence with, but a knock's verdict is published before
            // any reply could be sent.
            let (_, _, datagram) = knock(&discovery);
            let _socket = send(address, &datagram).await;
            let pitch = dog
                .reach("the knock judged", &mut pitcher.state(), |state| {
                    state.pitch.datagrams >= 1
                })
                .await
                .pitch;
            assert_eq!(pitch.datagrams, 1);
            assert_eq!(pitch.unkeyed, 1);
            assert_eq!(pitch.answered, 0);
        },
    )
    .await;
}
