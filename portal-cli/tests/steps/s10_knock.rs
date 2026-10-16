//! Step 10: Knock

use std::time::Duration;

use portal::{quinn, transport::TunnelKey};

use crate::support::network::{deploy, discover, group, knock, loopback, send_and_listen};

const QUIET: Duration = Duration::from_millis(700);

#[tokio::test(flavor = "multi_thread")]
async fn the_pitcher_answers_nothing_but_a_valid_knock() {
    let community = deploy(2, |_| {});
    let [pitcher_key] = group(&community.manifest, "members", 1).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let _publication = pitcher.publish(vec![address]).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    for datagram in [
        vec![0; 64],
        vec![7; 63],
        vec![7; 65],
        vec![1],
        vec![0x5a; 1200],
    ] {
        let (_, reply) = send_and_listen(address, &datagram, QUIET).await;
        assert_eq!(reply, None, "{} bytes", datagram.len());
    }
    let telemetry = pitcher.state().now().pitch;
    assert_eq!(telemetry.datagrams, 5);
    assert_eq!(telemetry.rejected(), 5);
    assert_eq!(telemetry.answered, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_answers_one_knock() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let _publication = pitcher.publish(vec![address]).unwrap();
    let discovery = discover(&community.manifest, &catcher_key).await;

    let (tunnel_key, knock_key, datagram) = knock(&discovery);
    let (_, reply) = send_and_listen(address, &datagram, QUIET).await;
    let pin_p = knock_key
        .open_reply(tunnel_key.pin(), &reply.expect("a reply"))
        .expect("a valid reply");
    assert_ne!(&pin_p, tunnel_key.pin());

    // A recorded knock replayed later, or a fresh one for the same window, gets nothing.
    let (_, replayed) = send_and_listen(address, &datagram, QUIET).await;
    assert_eq!(replayed, None);
    let (_, _, again) = knock(&discovery);
    let (_, fresh) = send_and_listen(address, &again, QUIET).await;
    assert_eq!(fresh, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copied_knock_that_arrives_first_spends_the_window_and_gains_nothing() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let _publication = pitcher.publish(vec![address]).unwrap();
    let discovery = discover(&community.manifest, &catcher_key).await;
    let (catcher_key, knock_key, datagram) = knock(&discovery);

    // A copy sent first, from another source, is answered...
    let (copier, reply) = send_and_listen(address, &datagram, QUIET).await;
    let pin_p = knock_key
        .open_reply(catcher_key.pin(), &reply.expect("a reply"))
        .unwrap();
    // ...but its source does not hold the key behind the knock's pin, so its handshake fails.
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
    if let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(10), handshake).await {
        let closed = tokio::time::timeout(Duration::from_secs(5), connection.closed()).await;
        assert!(
            closed.is_ok(),
            "the pitcher closed the impostor's connection"
        );
    }

    // The window is spent: the catcher's own knock gets nothing.
    let (_, late) = send_and_listen(address, &datagram, QUIET).await;
    assert_eq!(late, None);
    let telemetry = pitcher.state().now().pitch;
    assert_eq!((telemetry.tunnels, telemetry.failed_handshakes), (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_publications_windows_answer_no_knock() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let publication = pitcher.publish(vec![address]).unwrap();
    let discovery = discover(&community.manifest, &catcher_key).await;
    publication.retire();

    let (_, _, datagram) = knock(&discovery);
    let (_, reply) = send_and_listen(address, &datagram, QUIET).await;
    assert_eq!(reply, None);
    assert_eq!(pitcher.state().now().pitch.rejected(), 1);
}

// Windows routes all of 127.0.0.0/8 to itself but sends only from 127.0.0.1 there, so this
// loopback stand-in for a host with several addresses runs where loopback has them all.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_reply_leaves_from_the_knocked_address() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    // Bound to every local address, published at one of them that is not the default source.
    let pitcher = portal.pitcher(&["0.0.0.0:0".parse().unwrap()]).unwrap();
    let port = pitcher.local_addresses()[0].port();
    let knocked = std::net::SocketAddr::from(([127, 0, 0, 77], port));
    let _publication = pitcher.publish(vec![knocked]).unwrap();
    let discovery = discover(&community.manifest, &catcher_key).await;

    let (tunnel_key, knock_key, datagram) = knock(&discovery);
    let socket = tokio::net::UdpSocket::bind(loopback()).await.unwrap();
    socket.send_to(&datagram, knocked).await.unwrap();
    let mut reply = [0; 64];
    let (length, from) = tokio::time::timeout(QUIET, socket.recv_from(&mut reply))
        .await
        .expect("a reply")
        .unwrap();
    assert_eq!(from, knocked);
    assert!(
        knock_key
            .open_reply(tunnel_key.pin(), &reply[..length])
            .is_some()
    );
}
