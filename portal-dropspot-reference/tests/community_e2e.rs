use std::{
    net::UdpSocket,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, OnceLock},
    time::Duration,
};

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use portal::{
    ActionValidity, ChannelGrant, DropspotCommunityConfig, DropspotReadState,
    DropspotRendezvousProvider, DropspotServerTarget, OperatorPolicy, PeerPolicy, PortalChannel,
    PortalClientSession, PortalListener, PortalSession, PortalTrustProfile, RendezvousContext,
    SystemClock, TunnelFailure, ACTION_EXPIRES_HEADER, ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER,
    ACTION_SEQUENCE_HEADER, DROPSPOT_COMMUNITY_SIZE, SESSION_PROOF_HEADER,
};
use tokio::sync::{oneshot, OwnedMutexGuard};

static COMMUNITY_LOCK: OnceLock<Arc<tokio::sync::Mutex<()>>> = OnceLock::new();

struct ReferenceCommunity {
    _guard: OwnedMutexGuard<()>,
    children: Vec<Child>,
    config: DropspotCommunityConfig,
    addresses: Vec<String>,
}

impl ReferenceCommunity {
    async fn start() -> Self {
        let guard = COMMUNITY_LOCK
            .get_or_init(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
            .lock_owned()
            .await;
        let binary = reference_binary();
        let reserved = (0..DROPSPOT_COMMUNITY_SIZE)
            .map(|_| {
                let socket = UdpSocket::bind("127.0.0.1:0").expect("dropspot socket");
                socket.local_addr().expect("dropspot address")
            })
            .collect::<Vec<_>>();
        let mut targets = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
        let mut children = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
        let mut addresses = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
        for (index, address) in reserved.iter().enumerate() {
            let child = Command::new(&binary)
                .arg(address.to_string())
                .arg("--endpoint")
                .arg(index.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("reference dropspot process");
            targets.push(
                DropspotServerTarget::new(format!("dropspot-{index:02}"), address.to_string())
                    .expect("dropspot target"),
            );
            addresses.push(address.to_string());
            children.push(child);
        }
        let config = DropspotCommunityConfig::new(targets).expect("dropspot community config");
        wait_for_community(&config).await;
        Self {
            _guard: guard,
            children,
            config,
            addresses,
        }
    }

    fn config(&self) -> &DropspotCommunityConfig {
        &self.config
    }

    fn route_dropspot_one_to_process_zero(&self) -> DropspotCommunityConfig {
        let targets = self
            .addresses
            .iter()
            .enumerate()
            .map(|(index, address)| {
                let address = if index == 1 {
                    &self.addresses[0]
                } else {
                    address
                };
                DropspotServerTarget::new(format!("dropspot-{index:02}"), address.clone())
                    .expect("misrouted dropspot target")
            })
            .collect();
        DropspotCommunityConfig::new(targets).expect("misrouted dropspot community config")
    }
}

async fn wait_for_community(config: &DropspotCommunityConfig) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Ok(observations) = portal::probe_dropspot_reads(config).await {
                if observations.len() == DROPSPOT_COMMUNITY_SIZE
                    && observations.iter().all(|observation| {
                        matches!(
                            observation.state,
                            DropspotReadState::Empty | DropspotReadState::Present { .. }
                        )
                    })
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reference community readiness timed out");
}

impl Drop for ReferenceCommunity {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn reference_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("CARGO_BIN_EXE_portal-dropspot-reference") {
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
        "portal-dropspot-reference.exe"
    } else {
        "portal-dropspot-reference"
    })
}

struct Profiles {
    endpoint: Arc<PortalTrustProfile>,
    operator: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    selector: portal::GrantSelector,
}

fn profiles(required_rounds: u8) -> Profiles {
    let root = portal::mint::mint_root().expect("root");
    let endpoint = portal::mint::mint_portal(&root).expect("endpoint");
    let operator = portal::mint::mint_portal(&root).expect("operator");
    let grant = ChannelGrant::new(
        "portal-e2e",
        "portal.e2e.v1",
        [0x5a; 32],
        required_rounds,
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
async fn sixteen_reference_processes_complete_the_dropspot_to_tunnel_journey() {
    let community = ReferenceCommunity::start().await;
    assert_eq!(community.children.len(), DROPSPOT_COMMUNITY_SIZE);
    let profiles = profiles(1);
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
        DropspotRendezvousProvider::from_config(community.config(), profiles.endpoint.clone())
            .expect("endpoint provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.endpoint.clone(),
        profiles.selector.clone(),
    )
    .expect("endpoint session");
    let mut operator_session = PortalSession::new(
        DropspotRendezvousProvider::from_config(community.config(), profiles.operator.clone())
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
async fn one_reference_process_can_exit_while_the_community_discovers() {
    let mut community = ReferenceCommunity::start().await;
    let mut stopped = community
        .children
        .pop()
        .expect("sixteenth reference process");
    stopped.kill().expect("stop reference process");
    stopped.wait().expect("reference process exit");
    let profiles = profiles(1);
    let rendezvous =
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x77; 32])
            .expect("rendezvous");
    let mut endpoint_session = PortalSession::new(
        DropspotRendezvousProvider::from_config(community.config(), profiles.endpoint.clone())
            .expect("endpoint provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.endpoint.clone(),
        profiles.selector.clone(),
    )
    .expect("endpoint session");
    let mut operator_session = PortalSession::new(
        DropspotRendezvousProvider::from_config(community.config(), profiles.operator.clone())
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

#[tokio::test]
async fn reference_process_rejects_a_request_for_another_dropspot() {
    let community = ReferenceCommunity::start().await;
    let misrouted = community.route_dropspot_one_to_process_zero();
    let observations = portal::probe_dropspot_reads(&misrouted).await.unwrap();
    let dropspot_one = observations
        .iter()
        .find(|observation| observation.node.endpoint == 1)
        .expect("dropspot one observation");
    assert!(matches!(
        dropspot_one.state,
        portal::DropspotReadState::Failed { .. }
    ));
}

#[tokio::test]
async fn sixteen_reference_processes_recover_a_two_round_publication() {
    let community = ReferenceCommunity::start().await;
    let profiles = profiles(2);
    let rendezvous =
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x66; 32])
            .expect("rendezvous");
    let mut endpoint_session = PortalSession::new(
        DropspotRendezvousProvider::from_config(community.config(), profiles.endpoint.clone())
            .expect("endpoint provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.endpoint.clone(),
        profiles.selector.clone(),
    )
    .expect("endpoint session");
    let mut operator_session = PortalSession::new(
        DropspotRendezvousProvider::from_config(community.config(), profiles.operator.clone())
            .expect("operator provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.operator.clone(),
        profiles.selector.clone(),
    )
    .expect("operator session");
    endpoint_session.announce(rendezvous.clone()).await.unwrap();
    let discovered = operator_session.discover().await.unwrap();
    assert_eq!(discovered.rendezvous(), &rendezvous);
    assert_eq!(discovered.round(), 0);
    operator_session.close().await.unwrap();
    endpoint_session.close().await.unwrap();
}

#[tokio::test]
async fn rejected_negotiation_leaves_the_process_community_for_an_honest_operator() {
    let community = ReferenceCommunity::start().await;
    let profiles = profiles(1);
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
        [0x67; 32],
    )
    .expect("rendezvous");
    let (rejected_sender, rejected_receiver) = oneshot::channel();
    let (ready_sender, ready_receiver) = oneshot::channel();
    let (release_sender, release_receiver) = oneshot::channel();
    let endpoint_config = community.config().clone();
    let endpoint_profile = profiles.endpoint.clone();
    let endpoint_selector = profiles.selector.clone();
    let endpoint_grant = profiles.grant.clone();
    let endpoint_task = tokio::spawn(async move {
        let mut endpoint_session = PortalSession::new(
            DropspotRendezvousProvider::from_config(&endpoint_config, endpoint_profile.clone())
                .expect("endpoint provider"),
            PortalChannel::from_grant(&endpoint_grant),
            endpoint_profile,
            endpoint_selector,
        )
        .expect("endpoint session");
        endpoint_session.announce(rendezvous.clone()).await.unwrap();
        let incoming = listener.accept().await.unwrap();
        assert!(endpoint_session.accept(incoming).await.is_err());
        rejected_sender.send(()).unwrap();
        let incoming = listener.accept().await.unwrap();
        endpoint_session.accept(incoming).await.unwrap();
        ready_sender.send(()).unwrap();
        release_receiver.await.unwrap();
        endpoint_session.close().await.unwrap();
    });

    let mut operator_session = PortalSession::new(
        DropspotRendezvousProvider::from_config(community.config(), profiles.operator.clone())
            .expect("operator provider"),
        PortalChannel::from_grant(&profiles.grant),
        profiles.operator.clone(),
        profiles.selector.clone(),
    )
    .expect("operator session");
    let discovered = operator_session.discover().await.unwrap();
    let wrong_channel = PortalChannel::new("portal-e2e", "portal.e2e.v1", [0x6b; 32], 1).unwrap();
    let result = PortalClientSession::connect(
        discovered.clone(),
        wrong_channel,
        profiles.operator.clone(),
        profiles.grant.clone(),
    )
    .await;
    let error = match result {
        Ok(_) => panic!("wrong channel negotiation was accepted"),
        Err(error) => error,
    };
    assert_eq!(
        error.downcast_ref::<TunnelFailure>(),
        Some(&TunnelFailure::ChannelMismatch)
    );
    rejected_receiver.await.unwrap();
    operator_session.connect(discovered).await.unwrap();
    ready_receiver.await.unwrap();
    release_sender.send(()).unwrap();
    endpoint_task.await.unwrap();
    operator_session.close().await.unwrap();
}
