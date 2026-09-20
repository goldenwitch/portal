use std::{
    net::UdpSocket,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use portal::{
    ActionValidity, BoardConfig, BoardRendezvousProvider, BoardServerTarget, ChannelGrant,
    OperatorPolicy, PeerPolicy, PortalChannel, PortalListener, PortalSession, PortalTrustProfile,
    RendezvousContext, SystemClock, ACTION_EXPIRES_HEADER, ACTION_ID_HEADER,
    ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER, BOARD_ENDPOINT_COUNT, SESSION_PROOF_HEADER,
};
use tokio::sync::oneshot;

struct ReferenceFleet {
    children: Vec<Child>,
    config: BoardConfig,
}

impl ReferenceFleet {
    async fn start() -> Self {
        let binary = reference_binary();
        let reserved = (0..BOARD_ENDPOINT_COUNT)
            .map(|_| {
                let socket = UdpSocket::bind("127.0.0.1:0").expect("board socket");
                socket.local_addr().expect("board address")
            })
            .collect::<Vec<_>>();
        let mut targets = Vec::with_capacity(BOARD_ENDPOINT_COUNT);
        let mut children = Vec::with_capacity(BOARD_ENDPOINT_COUNT);
        for (index, address) in reserved.iter().enumerate() {
            let child = Command::new(&binary)
                .arg(address.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("reference board process");
            targets.push(
                BoardServerTarget::new(format!("board-{index:02}"), address.to_string())
                    .expect("board target"),
            );
            children.push(child);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        Self {
            children,
            config: BoardConfig::new(targets).expect("board fleet config"),
        }
    }

    fn config(&self) -> &BoardConfig {
        &self.config
    }
}

impl Drop for ReferenceFleet {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn reference_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("CARGO_BIN_EXE_portal-board-reference") {
        return PathBuf::from(path);
    }
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace")
        .to_owned();
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("target"));
    target.join("debug").join(if cfg!(windows) {
        "portal-board-reference.exe"
    } else {
        "portal-board-reference"
    })
}

struct Profiles {
    endpoint: Arc<PortalTrustProfile>,
    operator: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    selector: portal::GrantSelector,
}

fn profiles() -> Profiles {
    let root = portal::mint::mint_root().expect("root");
    let endpoint = portal::mint::mint_portal(&root).expect("endpoint");
    let operator = portal::mint::mint_portal(&root).expect("operator");
    let grant = ChannelGrant::new(
        "portal-e2e",
        "portal.e2e.v1",
        [0x5a; 32],
        1,
        operator.identity_certificate_digest(),
        endpoint.identity_certificate_digest(),
    )
    .expect("grant");
    let selector = grant.selector_for_policy();
    let peer = PeerPolicy::new(
        "endpoint.test",
        endpoint.identity_certificate_digest(),
        endpoint.discovery_encryption_public_key(),
        endpoint.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("peer policy");
    let operator_policy = OperatorPolicy::new(
        operator.identity_certificate_digest(),
        "operator.test",
        operator.discovery_encryption_public_key(),
        operator.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("operator policy");
    let endpoint_profile = endpoint
        .profile_builder("endpoint.test")
        .expect("endpoint profile builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_policy.clone())
        .channel_grant(grant.clone())
        .build()
        .expect("endpoint profile");
    let operator_profile = operator
        .profile_builder("operator.test")
        .expect("operator profile builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer)
        .operator_policy(operator_policy)
        .channel_grant(grant.clone())
        .build()
        .expect("operator profile");
    Profiles {
        endpoint: endpoint_profile,
        operator: operator_profile,
        grant,
        selector,
    }
}

#[tokio::test]
async fn sixteen_reference_processes_complete_the_board_to_tunnel_journey() {
    let fleet = ReferenceFleet::start().await;
    assert_eq!(fleet.children.len(), BOARD_ENDPOINT_COUNT);
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("listener address"),
        )
        .expect("portal listener"),
    );
    let rendezvous = RendezvousContext::new_with_nonce(
        listener.local_addr().expect("listener address").to_string(),
        "endpoint.test",
        [0x44; 32],
    )
    .expect("rendezvous");
    let mut endpoint_session = PortalSession::new(
        BoardRendezvousProvider::from_config(fleet.config(), profiles.endpoint.clone())
            .expect("endpoint provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.endpoint.clone(),
        profiles.selector.clone(),
    )
    .expect("endpoint session");
    let mut operator_session = PortalSession::new(
        BoardRendezvousProvider::from_config(fleet.config(), profiles.operator.clone())
            .expect("operator provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.operator.clone(),
        profiles.selector.clone(),
    )
    .expect("operator session");
    let (response_read_sender, response_read_receiver) = oneshot::channel();
    let endpoint_task = tokio::spawn(async move {
        let _publication = endpoint_session.announce(rendezvous.clone()).await?;
        let incoming = listener.accept().await?;
        endpoint_session.accept(incoming).await?;
        let mut request = endpoint_session
            .next_request()
            .await?
            .ok_or_else(|| "request stream closed".to_owned())?;
        let body = portal::collect_server_body(&mut request.stream).await?;
        assert_eq!(body, b"portal-e2e-payload");
        request
            .stream
            .send_response(Response::builder().status(StatusCode::OK).body(())?)
            .await?;
        request
            .stream
            .send_data(Bytes::from_static(b"portal-e2e-response"))
            .await?;
        request.stream.finish().await?;
        response_read_receiver
            .await
            .map_err(|_| "response read signal closed".to_owned())?;
        endpoint_session.close().await?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });

    let discovered = operator_session.discover().await.unwrap();
    operator_session.connect(discovered).await.unwrap();
    let window = operator_session
        .agreement()
        .expect("agreement")
        .action_window()
        .unwrap();
    let action = ActionValidity::new(
        "e2e-action",
        1,
        operator_session.session_nonce().expect("session nonce"),
        window.earliest_millis(),
        window.latest_millis(),
    )
    .unwrap();
    let request = Request::builder()
        .method(Method::POST)
        .uri("https://endpoint.test/portal.e2e/action")
        .header(
            SESSION_PROOF_HEADER,
            operator_session.action_proof_hex(&action).unwrap(),
        )
        .header(ACTION_ID_HEADER, action.action_id())
        .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
        .header(
            ACTION_NOT_BEFORE_HEADER,
            action.not_before_millis().to_string(),
        )
        .header(
            ACTION_EXPIRES_HEADER,
            action.expires_at_millis().to_string(),
        )
        .body(())
        .unwrap();
    let mut stream = operator_session.send_request(request).await.unwrap();
    stream
        .send_data(Bytes::from_static(b"portal-e2e-payload"))
        .await
        .unwrap();
    stream.finish().await.unwrap();
    assert_eq!(
        stream.recv_response().await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        portal::collect_client_body(&mut stream).await.unwrap(),
        b"portal-e2e-response"
    );
    response_read_sender.send(()).unwrap();
    endpoint_task.await.unwrap().unwrap();
    operator_session.close().await.unwrap();
}

#[tokio::test]
async fn one_reference_process_can_exit_while_the_fleet_discovers() {
    let mut fleet = ReferenceFleet::start().await;
    fleet
        .children
        .pop()
        .expect("sixteenth reference process")
        .kill()
        .expect("stop reference process");
    let profiles = profiles();
    let rendezvous =
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x77; 32])
            .expect("rendezvous");
    let mut endpoint_session = PortalSession::new(
        BoardRendezvousProvider::from_config(fleet.config(), profiles.endpoint.clone())
            .expect("endpoint provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.endpoint.clone(),
        profiles.selector.clone(),
    )
    .expect("endpoint session");
    let mut operator_session = PortalSession::new(
        BoardRendezvousProvider::from_config(fleet.config(), profiles.operator.clone())
            .expect("operator provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.operator.clone(),
        profiles.selector.clone(),
    )
    .expect("operator session");
    endpoint_session.announce(rendezvous.clone()).await.unwrap();
    let discovered = operator_session.discover().await.unwrap();
    assert_eq!(discovered.rendezvous(), &rendezvous);
    operator_session.close().await.unwrap();
    endpoint_session.close().await.unwrap();
}
