//! Step 11: Handshake

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use portal::{
    CatcherStatus, Failure, OsEntropy, PitchTelemetry, PitcherStatus, PublicationStatus,
    core::publication::Publication as Rounds, quinn, quinn::rustls::pki_types::CertificateDer,
    transport::TunnelKey,
};
use tokio::{
    net::UdpSocket,
    sync::{oneshot, watch},
};

use crate::support::{
    network::{
        Discoveries, deploy, echo, emitting, exchange, fence, loopback, portals, publishing, send,
    },
    watchdog::{WATCHDOG, watched},
};

fn peer_key(connection: &quinn::Connection) -> Vec<u8> {
    let identity = connection.peer_identity().expect("a peer key");
    let keys = identity
        .downcast::<Vec<CertificateDer<'static>>>()
        .expect("raw public keys");
    keys[0].to_vec()
}

#[test]
fn concurrent_tunnels_hold_distinct_keys_each_from_its_own_knock() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, first_portal, second_portal] = portals(&community.manifest);
        let (pitcher, _publication) = publishing(&dog, &pitcher_portal);
        let pitcher = Arc::new(pitcher);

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
        dog.show("the first catcher", first.state());
        dog.show("the second catcher", second.state());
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
    });
}

#[test]
fn quic_from_a_source_no_knock_admitted_gets_no_packet() {
    watched(|dog| async move {
        let community = deploy(2, |_| {});
        let [pitcher_portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &pitcher_portal);
        let address = pitcher.local_addresses()[0];

        // A relay between a QUIC client and the pitcher: it forwards the client's datagrams from
        // `back`, and counts what the pitcher sends back there, until it is stopped.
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

        let key = TunnelKey::generate(community.manifest.protocol().pin).unwrap();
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
        let (back, forwarded, returned) = dog.event("the relay stopping", relayed).await.unwrap();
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
    });
}

#[test]
fn one_admission_admits_one_handshake_under_the_pinned_keys() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        // The fence's knock is the only datagram reaching the pitcher, and its verdict is
        // published before its reply leaves.
        let socket = UdpSocket::bind(loopback()).await.unwrap();
        let before = pitcher.state().now().pitch;
        let (tunnel_key, pin_p) = fence(&dog, &socket, address, &mut discoveries).await;
        let judged = dog
            .reach("the knock judged", &mut pitcher.state(), |state| {
                state.pitch.datagrams > before.datagrams
            })
            .await
            .pitch;
        assert_eq!(judged.answered, before.answered + 1, "{judged:?}");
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
        // second handshake is ignored; after, its datagrams are judged as knocks. Neither sends
        // anything.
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
    });
}

#[test]
fn an_admission_whose_handshake_never_comes_fails_at_its_deadline() {
    watched(|dog| async move {
        // No handshake budget: an admission passes its deadline once its reply has left.
        let community = deploy(4, |settings| {
            settings.lifecycle.handshake_budget_seconds = 0
        });
        let [portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        let socket = UdpSocket::bind(loopback()).await.unwrap();
        fence(&dog, &socket, address, &mut discoveries).await;

        let mut state = pitcher.state();
        let pitch = dog
            .reach(
                "the fence's admission past its deadline",
                &mut state,
                |state| state.pitch.failed_handshakes >= 1,
            )
            .await
            .pitch;
        assert_eq!(
            (pitch.answered, pitch.failed_handshakes, pitch.tunnels),
            (1, 1, 0)
        );
        assert_eq!(
            dog.event("the pitcher's failure", state.wait_for_failure())
                .await,
            Ok(Failure::DeadlineExceeded)
        );
    });
}

/// A relay in front of a pitcher, at `address`, for a publication to advertise. It passes on
/// the first knock it reads, and after it the first `passed` datagrams that knock's socket sends;
/// it holds the rest that socket sends until released, then passes on what it held and all that
/// follows. It sends the pitcher's datagrams back to that socket, and drops the rest.
struct Relay {
    address: SocketAddr,
    /// Datagrams sent on to the pitcher.
    forwarded: watch::Receiver<usize>,
    /// Datagrams held.
    held: watch::Receiver<usize>,
    /// The pitcher's datagrams sent back to the knock's socket.
    returned: watch::Receiver<usize>,
    release: Option<oneshot::Sender<()>>,
}

impl Relay {
    async fn new(pitcher: SocketAddr, passed: usize) -> Self {
        let front = UdpSocket::bind(loopback()).await.unwrap();
        let back = UdpSocket::bind(loopback()).await.unwrap();
        let address = front.local_addr().unwrap();
        let (forwarding, forwarded) = watch::channel(0);
        let (holding, held) = watch::channel(0);
        let (returning, returned) = watch::channel(0);
        let (release, mut released) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let (mut forward, mut backward) = ([0; 2048], [0; 2048]);
            let mut knocker = None;
            let mut after_the_knock = 0;
            let mut kept: Option<Vec<Vec<u8>>> = Some(Vec::new());
            loop {
                let passing = tokio::select! {
                    _ = &mut released, if kept.is_some() => kept.take().unwrap(),
                    Ok((length, from)) = front.recv_from(&mut forward) => {
                        let datagram = forward[..length].to_vec();
                        match (knocker, &mut kept) {
                            (None, _) => knocker = Some(from),
                            (Some(knocked), _) if knocked != from => continue,
                            _ if after_the_knock < passed => after_the_knock += 1,
                            (_, Some(kept)) => {
                                kept.push(datagram);
                                holding.send_replace(kept.len());
                                continue;
                            }
                            (_, None) => {}
                        }
                        vec![datagram]
                    }
                    Ok((length, _)) = back.recv_from(&mut backward) => {
                        if let Some(knocker) = knocker
                            && front.send_to(&backward[..length], knocker).await.is_ok()
                        {
                            returning.send_modify(|count| *count += 1);
                        }
                        continue;
                    }
                };
                for datagram in passing {
                    if back.send_to(&datagram, pitcher).await.is_ok() {
                        forwarding.send_modify(|count| *count += 1);
                    }
                }
            }
        });
        Self {
            address,
            forwarded,
            held,
            returned,
            release: Some(release),
        }
    }

    fn release(&mut self) {
        self.release.take().unwrap().send(()).unwrap();
    }
}

#[test]
fn a_handshake_that_comes_after_its_publication_retired_gets_no_packet() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, catcher_portal] = portals(&community.manifest);
        let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
        // The relay holds the whole dial.
        let mut relay = Relay::new(pitcher.local_addresses()[0], 0).await;
        let publication = pitcher.publish(vec![relay.address]).unwrap();
        let mut pitched = dog.show("the pitcher", pitcher.state());
        dog.show("the publication", publication.state());

        let catcher = catcher_portal.catcher();
        dog.show("the catcher", catcher.state());
        let catch = catcher.catch();
        tokio::pin!(catch);
        tokio::select! {
            caught = &mut catch => panic!(
                "the catch ended before its dial reached the relay: {:?}",
                caught.map(|tunnel| tunnel.window())
            ),
            dialed = dog.event(
                "the dial after the answered knock, held at the relay",
                relay.held.wait_for(|count| *count >= 1),
            ) => {
                dialed.expect("the relay runs for the whole test");
            }
        }
        // The knock was answered, and its admission fails as the publication retires.
        assert_eq!(pitched.now().pitch.answered, 1);
        publication.retire();
        let pitch = pitched.now().pitch;
        assert_eq!(
            (pitch.answered, pitch.failed_handshakes),
            (1, 1),
            "{pitch:?}"
        );
        assert_eq!(
            dog.event("the pitcher's failure", pitched.wait_for_failure())
                .await,
            Ok(Failure::PublicationInactive)
        );

        // The dial reaches the pitcher from a source no longer admitted: every datagram of it is
        // judged as a candidate knock, so QUIC never sees one and sends nothing.
        relay.release();
        let forwarded = *dog
            .event(
                "the held dial passed on",
                relay.forwarded.wait_for(|count| *count >= 2),
            )
            .await
            .expect("the relay runs for the whole test");
        let pitch = dog
            .reach("every datagram passed on judged", &mut pitched, |state| {
                state.pitch.datagrams >= forwarded as u64
            })
            .await
            .pitch;
        assert_eq!(pitch.malformed, pitch.datagrams - 1, "{pitch:?}");
        assert_eq!(
            (
                pitch.answered,
                pitch.failed_handshakes,
                pitch.ignored_handshakes,
                pitch.tunnels
            ),
            (1, 1, 0, 0)
        );
        assert_eq!(
            *relay.returned.borrow(),
            1,
            "only the knock's reply came back"
        );
    });
}

#[test]
fn a_publication_retired_mid_handshake_yields_no_tunnel_on_either_side() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, catcher_portal] = portals(&community.manifest);
        let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
        // The relay passes on the dial's first datagram, and holds the rest of the catcher's side
        // of the handshake, so the pitcher's side cannot complete.
        let mut relay = Relay::new(pitcher.local_addresses()[0], 1).await;
        let publication = pitcher.publish(vec![relay.address]).unwrap();
        let mut pitched = dog.show("the pitcher", pitcher.state());
        dog.show("the publication", publication.state());

        let catcher = catcher_portal.catcher();
        let mut catching = dog.show("the catcher", catcher.state());
        let catch = catcher.catch();
        tokio::pin!(catch);
        tokio::select! {
            caught = &mut catch => panic!(
                "the catch ended before the pitcher began its handshake: {:?}",
                caught.map(|tunnel| tunnel.window())
            ),
            begun = dog.event(
                "the pitcher's first handshake packet, after its reply",
                relay.returned.wait_for(|count| *count >= 2),
            ) => {
                begun.expect("the relay runs for the whole test");
            }
        }
        publication.retire();
        let pitch = dog
            .reach("the pitcher's handshake abandoned", &mut pitched, |state| {
                state.pitch.failed_handshakes >= 1
            })
            .await
            .pitch;
        assert_eq!(
            (pitch.answered, pitch.failed_handshakes, pitch.tunnels),
            (1, 1, 0)
        );
        assert_eq!(
            dog.event("the pitcher's failure", pitched.wait_for_failure())
                .await,
            Ok(Failure::PublicationInactive)
        );

        relay.release();
        let failed = tokio::select! {
            caught = &mut catch => panic!(
                "a publication retired mid-handshake yielded a tunnel, or the catch ended: {:?}",
                caught.map(|tunnel| tunnel.window())
            ),
            failed = dog.reach(
                "the catcher's dial failed",
                &mut catching,
                |state| state.catch.failed_dials >= 1,
            ) => failed.catch,
        };
        assert_eq!((failed.answered, failed.failed_dials), (1, 1));
    });
}

#[test]
fn retirement_ends_publishing_but_a_completed_tunnel_keeps_working() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal, catcher_portal, late_portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &pitcher_portal);
        let pitcher = Arc::new(pitcher);
        let catcher = catcher_portal.catcher();
        dog.show("the first catcher", catcher.state());
        let accepting = pitcher.clone();
        tokio::spawn(async move { echo(accepting.accept().await.unwrap()).await });
        let tunnel = dog.event("the first catch", catcher.catch()).await.unwrap();
        // The pitcher publishes its tunnel a moment after the catcher's dial returns.
        dog.reach(
            "the pitcher's side of the tunnel",
            &mut pitcher.state(),
            |state| state.pitch.tunnels >= 1,
        )
        .await;

        // A knock task already sending when `catch` returned still counts its knock, so the
        // first catcher's knocks are read once it has stopped, and each has its verdict before
        // the counts below are taken.
        let mut first = catcher.state();
        drop(catcher);
        let knocks = dog
            .settled("the first catcher stopped", &mut first)
            .await
            .catch
            .knocks;
        dog.wait_for("the first catch dialed", &mut first, CatcherStatus::Dialing)
            .await;
        dog.reach(
            "every knock of the first catcher judged",
            &mut pitcher.state(),
            |state| state.pitch.datagrams >= knocks,
        )
        .await;

        pitcher_portal.retire();
        assert_eq!(publication.state().now().status, PublicationStatus::Retired);
        dog.wait_for(
            "the pitcher retired with its Portal",
            &mut pitcher.state(),
            PitcherStatus::Retired,
        )
        .await;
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

        // A catcher that observes the retired windows from lingering pitches knocks them, and
        // gets no answer.
        let late = late_portal.catcher();
        let mut late_state = dog.show("the late catcher", late.state());
        let knocked = tokio::select! {
            caught = late.catch() => match caught {
                Ok(tunnel) => panic!(
                    "a retired window yielded a tunnel to {}",
                    tunnel.quic().remote_address()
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
    });
}

#[test]
fn a_catch_fails_at_once_when_its_portal_retires_mid_dial() {
    watched(|dog| async move {
        // A handshake budget and idle timeout past the watchdog, so only retirement can end the
        // dial.
        let community = deploy(4, |settings| {
            let past_the_watchdog = 2 * WATCHDOG.as_secs();
            settings.lifecycle.handshake_budget_seconds = past_the_watchdog;
            settings.lifecycle.idle_timeout_seconds = past_the_watchdog;
        });
        let [portal] = portals(&community.manifest);
        // A pitcher by hand: it publishes the address of a socket that answers a knock and
        // never answers the handshake that follows.
        let pitcher = UdpSocket::bind(loopback()).await.unwrap();
        let address = pitcher.local_addr().unwrap();
        let rounds = Rounds::new(*portal.parameters(), vec![address], &mut OsEntropy).unwrap();
        let rounds = Arc::new(Mutex::new(rounds));
        let emitting = emitting(&portal, rounds.clone());
        let catcher = portal.catcher();
        let mut state = dog.show("the catcher", catcher.state());
        let catching =
            tokio::spawn(async move { catcher.catch().await.err().map(|error| error.failure()) });
        let mut buffer = [0; 2048];
        loop {
            let (length, source) = dog
                .event("a knock", pitcher.recv_from(&mut buffer))
                .await
                .unwrap();
            let answered = rounds.lock().unwrap().answer(&buffer[..length], 0);
            if let Some(Ok(answer)) = answered {
                let reply = answer.knock_key.reply(&answer.pin_c, &[7; 32]);
                pitcher.send_to(&reply, source).await.unwrap();
                break;
            }
        }
        emitting.abort();

        dog.wait_for("the catch dialing", &mut state, CatcherStatus::Dialing)
            .await;
        portal.retire();
        let failure = dog
            .event("the catch ending with its Portal", catching)
            .await
            .unwrap();
        assert_eq!(failure, Some(Failure::InvalidState));
    });
}

#[test]
fn a_retired_portal_never_answers_a_knock() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [portal] = portals(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &portal);
        let address = pitcher.local_addresses()[0];
        // A fresh window, so retirement, not its knock lifetime, is what ends it.
        let mut discoveries = Discoveries::new(&community.manifest, portal.key(), &publication);
        let discovery = discoveries.fresh(&dog).await;
        portal.retire();

        // No live window is left to fence with, but a knock's verdict is published before any
        // reply could be sent.
        let (_, _, datagram) = discoveries.knock(&discovery);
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
    });
}
