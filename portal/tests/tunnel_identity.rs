use std::{error::Error, sync::Arc};

use h3::error::ConnectionError;
use h3_quinn::{quinn, Connection as H3Connection};
use http::Request;
use portal::{
    build_tunnel_context, client_config, collect_client_body, stage1_fields, stage3_fields,
    ActionValidity, ChannelGrant, OperatorPolicy, PeerPolicy, PortalChannel, PortalClientSession,
    PortalListener, PortalServerSession, PortalTrustProfile, PublicationRegistry,
    RendezvousBootstrap, RendezvousContext, SystemClock, TunnelError, BOOTSTRAP_DIGEST_HEADER,
    SESSION_NONCE_HEADER, SESSION_PROOF_HEADER, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER, TIME_OPERATOR_RECEIVED_HEADER, TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

struct Profiles {
    root: portal::mint::MintedRoot,
    operator_minted: portal::mint::MintedPortal,
    endpoint: Arc<PortalTrustProfile>,
    operator: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
}

fn profiles() -> Profiles {
    let root = portal::mint::mint_root().expect("root");
    let endpoint = portal::mint::mint_portal(&root).expect("endpoint");
    let operator = portal::mint::mint_portal(&root).expect("operator");
    let endpoint_digest = endpoint.identity_digest();
    let operator_digest = operator.identity_digest();
    let grant = ChannelGrant::new(
        "tunnel-test",
        "portal.tunnel.test",
        [0x5a; 32],
        1,
        operator_digest,
        endpoint_digest,
    )
    .expect("grant");
    let selector = grant.selector_for_policy();
    let endpoint_policy = PeerPolicy::new(
        "endpoint.test",
        endpoint_digest,
        endpoint.discovery_encryption_public_key(),
        endpoint.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("endpoint policy");
    let operator_policy = OperatorPolicy::new(
        operator_digest,
        "operator.test",
        operator.discovery_encryption_public_key(),
        operator.discovery_verification_public_key(),
        vec![selector],
    )
    .expect("operator policy");
    let endpoint_profile = endpoint
        .profile_builder("endpoint.test")
        .expect("endpoint builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(endpoint_policy.clone())
        .operator_policy(operator_policy.clone())
        .channel_grant(grant.clone())
        .build()
        .expect("endpoint profile");
    let operator_profile = operator
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(endpoint_policy)
        .operator_policy(operator_policy)
        .channel_grant(grant.clone())
        .build()
        .expect("operator profile");
    Profiles {
        root,
        operator_minted: operator,
        endpoint: endpoint_profile,
        operator: operator_profile,
        grant,
    }
}

fn channel() -> PortalChannel {
    PortalChannel::new("tunnel-test", "portal.tunnel.test", [0x5a; 32], 1).expect("channel")
}

fn rendezvous(_profiles: &Profiles, address: String, nonce: u8) -> RendezvousContext {
    RendezvousContext::new_with_nonce(address, "endpoint.test", [nonce; 32]).expect("rendezvous")
}

async fn open_pair(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    nonce: u8,
) -> Result<(PortalClientSession, PortalServerSession), TunnelError> {
    let rendezvous = rendezvous(profiles, listener.local_addr()?.to_string(), nonce);
    let server_rendezvous = rendezvous.clone();
    let server_channel = channel();
    let server_grant = profiles.grant.clone();
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    publications
        .register(server_rendezvous.clone(), server_grant)
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _ = ready_sender.send(());
        let incoming = listener.accept().await?;
        let client_leaf = incoming.peer_leaf_public_key().to_vec();
        let server = PortalServerSession::accept(incoming, server_channel, publications).await?;
        Ok::<_, TunnelError>((client_leaf, server))
    });
    ready_receiver.await.expect("listener task ready");
    let client = PortalClientSession::connect(
        &rendezvous,
        channel(),
        profiles.operator.clone(),
        profiles.grant.clone(),
    )
    .await?;
    let (_, server) = server_task.await.expect("server task join")?;
    Ok((client, server))
}

async fn open_keys(
    listener: Arc<PortalListener>,
    profiles: Arc<Profiles>,
    nonce: u8,
) -> Result<(Vec<u8>, Vec<u8>), TunnelError> {
    let (client, server) = open_pair(listener, &profiles, nonce).await?;
    let server_leaf = client.peer_leaf_public_key().to_vec();
    let client_leaf = server.peer_leaf_public_key().to_vec();
    client.finish().await?;
    Ok((client_leaf, server_leaf))
}

#[tokio::test]
async fn sequential_and_concurrent_connections_receive_fresh_leaf_keys() {
    let profiles = Arc::new(profiles());
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let first = open_keys(listener.clone(), profiles.clone(), 1)
        .await
        .expect("first");
    let second = open_keys(listener.clone(), profiles.clone(), 2)
        .await
        .expect("second");
    assert_ne!(first.0, second.0);
    assert_ne!(first.1, second.1);

    let left = tokio::spawn(open_keys(listener.clone(), profiles.clone(), 3));
    let right = tokio::spawn(open_keys(listener, profiles.clone(), 4));
    let left = left.await.expect("left join").expect("left connection");
    let right = right.await.expect("right join").expect("right connection");
    assert_ne!(left.0, right.0);
    assert_ne!(left.1, right.1);
}

#[tokio::test]
async fn exporter_bound_proof_cannot_cross_connections() {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (first_client, first_server) = open_pair(listener.clone(), &profiles, 7)
        .await
        .expect("first connection");
    let (mut second_client, mut second_server) = open_pair(listener, &profiles, 8)
        .await
        .expect("second connection");
    let window = second_client.agreement().action_window().expect("window");
    let action = ActionValidity::new(
        "replay",
        1,
        second_client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )
    .expect("action");
    let replayed = first_client.action_proof_hex(&action).expect("proof");
    let request = Request::builder()
        .method("POST")
        .uri("https://endpoint.test/app")
        .header(portal::SESSION_PROOF_HEADER, replayed)
        .header(portal::ACTION_ID_HEADER, action.action_id())
        .header(
            portal::ACTION_SEQUENCE_HEADER,
            action.sequence().to_string(),
        )
        .header(
            portal::ACTION_NOT_BEFORE_HEADER,
            action.not_before_millis().to_string(),
        )
        .header(
            portal::ACTION_EXPIRES_HEADER,
            action.expires_at_millis().to_string(),
        )
        .body(())
        .expect("request");
    let mut stream = second_client
        .send_request(request)
        .await
        .expect("request stream");
    stream.finish().await.expect("finish request");
    assert!(second_server.next_request().await.is_err());
    first_client.finish().await.expect("first finish");
    second_client.finish().await.expect("second finish");
    drop(first_server);
}

#[tokio::test]
async fn wrong_channel_key_fails_before_opening_exchange() {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let rendezvous = rendezvous(
        &profiles,
        listener.local_addr().expect("address").to_string(),
        9,
    );
    let listener_for_server = listener.clone();
    let server_task = tokio::spawn(async move { listener_for_server.accept().await });
    let wrong_channel = PortalChannel::new("tunnel-test", "portal.tunnel.test", [0x5b; 32], 1)
        .expect("wrong channel");
    let result = PortalClientSession::connect(
        &rendezvous,
        wrong_channel,
        profiles.operator.clone(),
        profiles.grant.clone(),
    )
    .await;
    assert!(result.is_err());
    assert!(server_task.await.expect("server join").is_ok());
}

#[tokio::test]
async fn retired_publication_is_rejected_before_opening_exchange() {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let rendezvous = rendezvous(
        &profiles,
        listener.local_addr().expect("address").to_string(),
        17,
    );
    let registry = PublicationRegistry::new(profiles.endpoint.clone());
    registry
        .register(rendezvous.clone(), profiles.grant.clone())
        .expect("publication");
    let nonce: [u8; 32] = rendezvous.session_nonce().try_into().expect("nonce");
    assert!(registry.retire(&nonce));

    let listener_for_server = listener.clone();
    let registry_for_server = registry.clone();
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _ = ready_sender.send(());
        let incoming = listener_for_server.accept().await?;
        PortalServerSession::accept(incoming, channel(), registry_for_server).await
    });
    ready_receiver.await.expect("server ready");
    let result =
        PortalClientSession::connect(&rendezvous, channel(), profiles.operator, profiles.grant)
            .await;
    assert!(result.is_err());
    assert!(server_task.await.expect("server join").is_err());
}

async fn reject_opening_request(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    nonce: u8,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let rendezvous = rendezvous(profiles, listener.local_addr()?.to_string(), nonce);
    let server_listener = listener.clone();
    let server_rendezvous = rendezvous.clone();
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    publications
        .register(server_rendezvous.clone(), profiles.grant.clone())
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _ = ready_sender.send(());
        let incoming = server_listener.accept().await?;
        PortalServerSession::accept(incoming, channel(), publications).await
    });
    ready_receiver.await.expect("server task ready");
    let config = portal::client_config(&rendezvous, profiles.operator.clone(), &profiles.grant)?;
    let local = "0.0.0.0:0".parse().expect("local address");
    let endpoint = quinn::Endpoint::client(local)?;
    let connection = endpoint
        .connect_with(config, rendezvous.address(), rendezvous.server_name())?
        .await?;
    let (mut driver, mut send_request) =
        h3::client::new(H3Connection::new(connection.clone())).await?;
    let driver_task = tokio::spawn(async move {
        Err::<(), ConnectionError>(std::future::poll_fn(|context| driver.poll_close(context)).await)
    });
    let mut builder = Request::builder().method(method).uri(format!(
        "https://{}{}",
        rendezvous.server_name(),
        path
    ));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    if let Ok(mut stream) = send_request.send_request(builder.body(())?).await {
        let _ = stream.finish().await;
        let _ = stream.recv_response().await;
    }
    connection.close(quinn::VarInt::from_u32(0), b"test complete");
    driver_task.abort();
    let _ = driver_task.await;
    endpoint.wait_idle().await;
    assert!(server_task.await.expect("server join").is_err());
    Ok(())
}

#[tokio::test]
async fn opening_rejects_wrong_method_order_and_missing_headers() {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    reject_opening_request(
        listener.clone(),
        &profiles,
        "GET",
        portal::TIME_PATH,
        &[],
        10,
    )
    .await
    .expect("wrong method");
    reject_opening_request(
        listener.clone(),
        &profiles,
        "POST",
        portal::TIME_PATH,
        &[
            (portal::SESSION_NONCE_HEADER, &"00".repeat(32)),
            (portal::BOOTSTRAP_DIGEST_HEADER, &"00".repeat(32)),
            (portal::SESSION_PROOF_HEADER, &"00".repeat(32)),
            (portal::TIME_OPERATOR_SENT_HEADER, "0"),
            (portal::TIME_OPERATOR_SENT_HEADER, "0"),
        ],
        14,
    )
    .await
    .expect("duplicate header");
    reject_opening_request(
        listener.clone(),
        &profiles,
        "POST",
        portal::TIME_PATH,
        &[
            (portal::SESSION_NONCE_HEADER, &"00".repeat(32)),
            (portal::BOOTSTRAP_DIGEST_HEADER, &"00".repeat(32)),
            (portal::SESSION_PROOF_HEADER, &"00".repeat(32)),
            (portal::TIME_OPERATOR_SENT_HEADER, "01"),
        ],
        15,
    )
    .await
    .expect("malformed timestamp");
    reject_opening_request(
        listener.clone(),
        &profiles,
        "POST",
        portal::TIME_CONFIRM_PATH,
        &[],
        11,
    )
    .await
    .expect("wrong order");
    reject_opening_request(listener, &profiles, "POST", portal::TIME_PATH, &[], 12)
        .await
        .expect("missing headers");
}

#[tokio::test]
async fn valid_chain_from_wrong_identity_under_common_root_is_rejected() {
    let profiles = profiles();
    let wrong_endpoint = portal::mint::mint_portal(&profiles.root).expect("wrong endpoint");
    let wrong_grant = ChannelGrant::new(
        profiles.grant.channel_id(),
        profiles.grant.domain(),
        [0x5a; 32],
        1,
        *profiles.grant.operator_identity_digest(),
        wrong_endpoint.identity_digest(),
    )
    .expect("wrong grant");
    let wrong_selector = wrong_grant.selector_for_policy();
    let wrong_peer = PeerPolicy::new(
        "endpoint.test",
        wrong_endpoint.identity_digest(),
        wrong_endpoint.discovery_encryption_public_key(),
        wrong_endpoint.discovery_verification_public_key(),
        vec![wrong_selector.clone()],
    )
    .expect("wrong peer policy");
    let operator_policy = OperatorPolicy::new(
        profiles.grant.operator_identity_digest().to_owned(),
        "operator.test",
        profiles.operator_minted.discovery_encryption_public_key(),
        profiles.operator_minted.discovery_verification_public_key(),
        vec![wrong_selector],
    )
    .expect("operator policy");
    let wrong_profile = wrong_endpoint
        .profile_builder("endpoint.test")
        .expect("wrong profile builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(wrong_peer)
        .operator_policy(operator_policy)
        .channel_grant(wrong_grant)
        .build()
        .expect("wrong profile");
    let listener = Arc::new(
        PortalListener::bind(
            wrong_profile,
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let rendezvous = rendezvous(
        &profiles,
        listener.local_addr().expect("address").to_string(),
        13,
    );
    let listener_for_server = listener.clone();
    let server_task = tokio::spawn(async move { listener_for_server.accept().await });
    let result =
        PortalClientSession::connect(&rendezvous, channel(), profiles.operator, profiles.grant)
            .await;
    assert!(result.is_err());
    assert!(server_task.await.expect("server join").is_err());
}

#[tokio::test]
async fn changed_initial_timestamp_at_confirmation_is_rejected(
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let rendezvous = rendezvous(
        &profiles,
        listener.local_addr().expect("address").to_string(),
        16,
    );
    let server_listener = listener.clone();
    let server_rendezvous = rendezvous.clone();
    let server_grant = profiles.grant.clone();
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    publications
        .register(server_rendezvous.clone(), server_grant)
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _ = ready_sender.send(());
        let incoming = server_listener.accept().await?;
        PortalServerSession::accept(incoming, channel(), publications).await
    });
    ready_receiver.await.expect("server ready");

    let config = client_config(&rendezvous, profiles.operator.clone(), &profiles.grant)?;
    let endpoint = quinn::Endpoint::client("0.0.0.0:0".parse()?)?;
    let connection = endpoint
        .connect_with(config, rendezvous.address(), rendezvous.server_name())?
        .await?;
    let bootstrap = RendezvousBootstrap::new(
        rendezvous.address(),
        rendezvous.server_name(),
        rendezvous.session_nonce(),
    )?;
    let context = build_tunnel_context(
        &bootstrap,
        profiles.grant.domain(),
        profiles.grant.channel_id(),
        profiles.grant.operator_identity_digest(),
        profiles.grant.endpoint_identity_digest(),
    )?;
    let context_digest = Sha256::digest(&context);
    let mut exporter = [0u8; 32];
    connection
        .export_keying_material(
            &mut exporter,
            b"EXPORTER-Portal-Authorization-v2",
            &context_digest,
        )
        .map_err(|error| format!("exporter failed: {error:?}"))?;
    let operator_sent = profiles
        .operator
        .trusted_time()?
        .checked_mul(1_000)
        .unwrap();
    let stage_one = profiles.grant.mac_capability().proof(
        &exporter,
        &context,
        1,
        &stage1_fields(operator_sent),
    )?;
    let (mut driver, mut send_request) =
        h3::client::new(H3Connection::new(connection.clone())).await?;
    let driver_task = tokio::spawn(async move {
        Err::<(), ConnectionError>(std::future::poll_fn(|context| driver.poll_close(context)).await)
    });
    let mut stream = send_request
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!("https://{}{TIME_PATH}", rendezvous.server_name()))
                .header(SESSION_NONCE_HEADER, hex(&bootstrap.session_nonce()[..]))
                .header(BOOTSTRAP_DIGEST_HEADER, hex(&bootstrap.sha256()?))
                .header(SESSION_PROOF_HEADER, hex(&stage_one))
                .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
                .body(())?,
        )
        .await?;
    stream.finish().await?;
    let response = stream.recv_response().await?;
    assert_eq!(response.status(), http::StatusCode::OK);
    let endpoint_received = response
        .headers()
        .get(TIME_ENDPOINT_RECEIVED_HEADER)
        .ok_or("missing endpoint received")?
        .to_str()?
        .parse::<i64>()?;
    let endpoint_sent = response
        .headers()
        .get(TIME_ENDPOINT_SENT_HEADER)
        .ok_or("missing endpoint sent")?
        .to_str()?
        .parse::<i64>()?;
    let _ = collect_client_body(&mut stream).await?;
    let changed_operator_sent = operator_sent.checked_add(1).ok_or("timestamp overflow")?;
    let operator_received = profiles
        .operator
        .trusted_time()?
        .checked_mul(1_000)
        .unwrap();
    let stage_three = profiles.grant.mac_capability().proof(
        &exporter,
        &context,
        3,
        &stage3_fields(
            changed_operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
        ),
    )?;
    let mut confirm = send_request
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "https://{}{TIME_CONFIRM_PATH}",
                    rendezvous.server_name()
                ))
                .header(SESSION_PROOF_HEADER, hex(&stage_three))
                .header(TIME_OPERATOR_SENT_HEADER, changed_operator_sent.to_string())
                .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
                .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
                .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
                .body(())?,
        )
        .await?;
    confirm.finish().await?;
    let _ = confirm.recv_response().await;
    connection.close(quinn::VarInt::from_u32(0), b"test complete");
    driver_task.abort();
    let _ = driver_task.await;
    endpoint.wait_idle().await;
    assert!(server_task.await.expect("server join").is_err());
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    output
}
