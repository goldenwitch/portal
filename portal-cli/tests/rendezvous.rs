//! A pitcher and a catcher of one group meet through a deployed community and carry HTTP/3.

mod support;

use portal::{bytes::Buf, bytes::Bytes, http};
use support::network::{RENDEZVOUS, deploy, loopback, portals};

#[tokio::test(flavor = "multi_thread")]
async fn a_pitcher_and_a_catcher_meet_and_carry_http3() {
    let community = deploy(4, |_| {});
    let [pitcher_portal, catcher_portal] = portals(&community.manifest, 2).try_into().unwrap();

    let pitcher = pitcher_portal.pitcher(&[loopback()]).unwrap();
    let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
    let catcher = catcher_portal.catcher();

    let served = tokio::spawn(async move {
        let mut tunnel = pitcher.accept().await.expect("a tunnel");
        let (request, mut stream) = tunnel.next_request().await.unwrap().expect("a request");
        let mut body = Vec::new();
        while let Some(mut chunk) = stream.recv_data().await.unwrap() {
            while chunk.has_remaining() {
                let piece = chunk.chunk().to_vec();
                chunk.advance(piece.len());
                body.extend(piece);
            }
        }
        stream
            .send_response(http::Response::builder().status(200).body(()).unwrap())
            .await
            .unwrap();
        stream
            .send_data(Bytes::from(format!(
                "{} {}",
                request.uri().path(),
                String::from_utf8(body).unwrap()
            )))
            .await
            .unwrap();
        stream.finish().await.unwrap();
        // The tunnel stays open until the catcher is done with it.
        while let Ok(Some(_)) = tunnel.next_request().await {}
        (tunnel.window(), pitcher.telemetry())
    });

    let tunnel = tokio::time::timeout(RENDEZVOUS, catcher.catch())
        .await
        .unwrap_or_else(|_| {
            panic!(
                "no rendezvous: {:?} {:?}",
                catcher.telemetry(),
                publication.telemetry()
            )
        })
        .unwrap();
    let mut sender = tunnel.sender();
    let request = http::Request::builder()
        .method("POST")
        .uri("https://portal/echo")
        .body(())
        .unwrap();
    let mut stream = sender.send_request(request).await.unwrap();
    stream
        .send_data(Bytes::from_static(b"hello"))
        .await
        .unwrap();
    stream.finish().await.unwrap();
    let response = stream.recv_response().await.unwrap();
    assert_eq!(response.status(), 200);
    let mut body = Vec::new();
    while let Some(mut chunk) = stream.recv_data().await.unwrap() {
        while chunk.has_remaining() {
            let piece = chunk.chunk().to_vec();
            chunk.advance(piece.len());
            body.extend(piece);
        }
    }
    assert_eq!(body, b"/echo hello");
    let window = tunnel.window();
    tunnel.close();

    let (served_window, telemetry) = served.await.unwrap();
    assert_eq!(served_window, window);
    assert_eq!(telemetry.tunnels, 1);
    assert!(publication.telemetry().stored > 0);
}
