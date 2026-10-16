//! Step 11: Handshake

use std::{sync::Arc, time::Duration};

use portal::{
    Failure, PublicationPhase, quinn, quinn::rustls::pki_types::CertificateDer,
    transport::TunnelKey,
};
use tokio::net::UdpSocket;

use crate::support::network::{
    RENDEZVOUS, deploy, discover, echo, exchange, group, knock, loopback, portals, send_and_listen,
};

fn peer_key(connection: &quinn::Connection) -> Vec<u8> {
    let identity = connection.peer_identity().expect("a peer key");
    let keys = identity
        .downcast::<Vec<CertificateDer<'static>>>()
        .expect("raw public keys");
    keys[0].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_tunnels_hold_distinct_keys_each_from_its_own_knock() {
    let community = deploy(4, |_| {});
    let [pitcher_portal, first_portal, second_portal] =
        portals(&community.manifest, 3).try_into().unwrap();
    let pitcher = Arc::new(pitcher_portal.pitcher(&[loopback()]).unwrap());
    let _publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();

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
    let (one, two) = tokio::time::timeout(RENDEZVOUS, async {
        tokio::join!(first.catch(), second.catch())
    })
    .await
    .unwrap();
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_ne!(one.window(), two.window(), "each window answers one knock");
    assert_eq!(exchange(&one, "one").await, b"/echo one");
    assert_eq!(exchange(&two, "two").await, b"/echo two");

    let (catcher_keys, pitcher_keys) = (
        served.await.unwrap(),
        (peer_key(one.quic()), peer_key(two.quic())),
    );
    assert_ne!(catcher_keys.0, catcher_keys.1);
    assert_ne!(pitcher_keys.0, pitcher_keys.1);
}

#[tokio::test(flavor = "multi_thread")]
async fn quic_from_a_source_no_knock_admitted_gets_no_packet() {
    let community = deploy(2, |_| {});
    let [pitcher_portal] = portals(&community.manifest, 1).try_into().unwrap();
    let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let _publication = pitcher.publish(vec![address]).unwrap();

    // A relay between a QUIC client and the pitcher counts what the pitcher sends back.
    let front = UdpSocket::bind(loopback()).await.unwrap();
    let back = UdpSocket::bind(loopback()).await.unwrap();
    let relay = front.local_addr().unwrap();
    let relayed = tokio::spawn(async move {
        let (mut forward, mut backward) = ([0; 2048], [0; 2048]);
        let mut returned = 0;
        let deadline = tokio::time::sleep(Duration::from_secs(2));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                Ok((length, _)) = front.recv_from(&mut forward) => {
                    back.send_to(&forward[..length], address).await.unwrap();
                }
                Ok(_) = back.recv_from(&mut backward) => returned += 1,
                _ = &mut deadline => return returned,
            }
        }
    });

    let key = TunnelKey::generate().unwrap();
    let (config, _) = key.dial_config([0; 32], Duration::from_secs(5));
    let endpoint = quinn::Endpoint::client(loopback()).unwrap();
    let attempt = endpoint.connect_with(config, relay, "127.0.0.1").unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), attempt).await;
    assert_eq!(relayed.await.unwrap(), 0, "the pitcher sent a packet");
    let telemetry = pitcher.state().now().pitch;
    assert!(telemetry.datagrams > 0);
    assert_eq!(telemetry.answered, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_admission_admits_one_handshake_under_the_pinned_keys() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let _publication = pitcher.publish(vec![address]).unwrap();
    let discovery = discover(&community.manifest, &catcher_key).await;

    let (tunnel_key, knock_key, datagram) = knock(&discovery);
    let (socket, reply) = send_and_listen(address, &datagram, Duration::from_secs(2)).await;
    let pin_p = knock_key
        .open_reply(tunnel_key.pin(), &reply.unwrap())
        .unwrap();
    let endpoint = quinn::Endpoint::new(
        quinn::EndpointConfig::default(),
        None,
        socket.into_std().unwrap(),
        Arc::new(quinn::TokioRuntime),
    )
    .unwrap();

    // A dial that expects another pin fails, and spends the admission's one handshake.
    let (wrong, check) = tunnel_key.dial_config([9; 32], Duration::from_secs(5));
    let failed = endpoint
        .connect_with(wrong, address, &address.ip().to_string())
        .unwrap()
        .await;
    assert!(failed.is_err());
    assert!(check.mismatched());
    let (right, _) = tunnel_key.dial_config(pin_p, Duration::from_secs(2));
    let second = tokio::time::timeout(
        Duration::from_secs(4),
        endpoint
            .connect_with(right, address, &address.ip().to_string())
            .unwrap(),
    )
    .await;
    assert!(
        !matches!(second, Ok(Ok(_))),
        "a second handshake on one admission"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(pitcher.state().now().pitch.tunnels, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn retirement_ends_publishing_but_a_completed_tunnel_keeps_working() {
    let community = deploy(4, |_| {});
    let [pitcher_portal, catcher_portal, late_portal] =
        portals(&community.manifest, 3).try_into().unwrap();
    let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    let catcher = catcher_portal.catcher();
    let pitcher = Arc::new(pitcher);
    let accepting = pitcher.clone();
    let (accepted, completed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let tunnel = accepting.accept().await.unwrap();
        accepted.send(()).unwrap();
        echo(tunnel).await
    });
    let tunnel = tokio::time::timeout(RENDEZVOUS, catcher.catch())
        .await
        .unwrap()
        .unwrap();
    // The pitcher's side of the handshake completes a moment after the catcher's.
    completed.await.unwrap();

    pitcher_portal.retire();
    assert_ne!(publication.state().now().phase, PublicationPhase::Active);
    assert_eq!(
        pitcher
            .publish(pitcher.local_addresses().to_vec())
            .unwrap_err()
            .failure(),
        Failure::PublicationInactive
    );
    assert_eq!(exchange(&tunnel, "still here").await, b"/echo still here");

    // A catcher that observes the retired windows from lingering pitches gets no tunnel.
    let late = late_portal.catcher();
    assert!(
        tokio::time::timeout(Duration::from_secs(3), late.catch())
            .await
            .is_err()
    );
    let telemetry = late.state().now().catch;
    assert!(telemetry.discoveries > 0, "{telemetry:?}");
    assert_eq!(telemetry.answered, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_knock_from_a_retired_portal_is_never_answered() {
    let community = deploy(4, |_| {});
    let [pitcher_key, catcher_key] = group(&community.manifest, "members", 2).try_into().unwrap();
    let portal = portal::Portal::from_key(pitcher_key).unwrap();
    let pitcher = portal.pitcher(&[loopback()]).unwrap();
    let address = pitcher.local_addresses()[0];
    let _publication = pitcher.publish(vec![address]).unwrap();
    let discovery = discover(&community.manifest, &catcher_key).await;
    portal.retire();
    let (_, _, datagram) = knock(&discovery);
    let (_, reply) = send_and_listen(address, &datagram, Duration::from_millis(700)).await;
    assert_eq!(reply, None);
}
