use std::{
    error::Error,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc,
    },
    time::Duration,
};

use bytes::Bytes;
use h3::error::ConnectionError;
use h3_quinn::{quinn, Connection as H3Connection, OpenStreams};
use http::{HeaderMap, Request};
use portal::{
    build_tunnel_context, client_config, collect_client_body, encode_hex, stage1_fields,
    stage3_fields, ActionValidity, AuthenticatedDiscovery, BoardEndpoint, ChannelGrant, ClockError,
    ClockSample, LifecycleParameters, LocalClock, OperatorPolicy, PeerPolicy, PortalChannel,
    PortalChannelCodec, PortalClientSession, PortalListener, PortalServerSession,
    PortalTrustProfile, PublicationRegistry, RendezvousBootstrap, RendezvousContext, SystemClock,
    TunnelError, TunnelFailure, WakeTimeAgreement, BOOTSTRAP_DIGEST_HEADER, SESSION_NONCE_HEADER,
    SESSION_PROOF_HEADER, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER, TIME_LIFETIME_HEADER, TIME_OPERATOR_RECEIVED_HEADER,
    TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

struct Profiles {
    root: portal::mint::MintedRoot,
    endpoint_minted: portal::mint::MintedPortal,
    operator_minted: portal::mint::MintedPortal,
    endpoint: Arc<PortalTrustProfile>,
    operator: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
}

fn profiles() -> Profiles {
    let clock: Arc<dyn LocalClock> = Arc::new(SystemClock);
    profiles_with_clock(clock)
}

fn profiles_with_clock(clock: Arc<dyn LocalClock>) -> Profiles {
    profiles_with_clock_and_parameters(clock, LifecycleParameters::default())
}

fn profiles_with_clock_and_parameters(
    clock: Arc<dyn LocalClock>,
    parameters: LifecycleParameters,
) -> Profiles {
    let root = portal::mint::mint_root().expect("root");
    let endpoint = portal::mint::mint_portal(&root).expect("endpoint");
    let operator = portal::mint::mint_portal(&root).expect("operator");
    let endpoint_digest = endpoint.identity_certificate_digest();
    let operator_digest = operator.identity_certificate_digest();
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
        .clock(clock.clone())
        .peer_policy(endpoint_policy.clone())
        .operator_policy(operator_policy.clone())
        .channel_grant(grant.clone())
        .parameters(parameters)
        .build()
        .expect("endpoint profile");
    let operator_profile = operator
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(clock)
        .peer_policy(endpoint_policy)
        .operator_policy(operator_policy)
        .channel_grant(grant.clone())
        .parameters(parameters)
        .build()
        .expect("operator profile");
    Profiles {
        root,
        endpoint_minted: endpoint,
        operator_minted: operator,
        endpoint: endpoint_profile,
        operator: operator_profile,
        grant,
    }
}

struct ControlledClock {
    unix_seconds: AtomicI64,
    available: AtomicBool,
}

impl ControlledClock {
    fn new(unix_seconds: i64) -> Self {
        Self {
            unix_seconds: AtomicI64::new(unix_seconds),
            available: AtomicBool::new(true),
        }
    }

    fn set(&self, unix_seconds: i64) {
        self.unix_seconds.store(unix_seconds, Ordering::SeqCst);
        self.available.store(true, Ordering::SeqCst);
    }

    fn set_unavailable(&self) {
        self.available.store(false, Ordering::SeqCst);
    }

    fn now(&self) -> i64 {
        self.unix_seconds.load(Ordering::SeqCst)
    }
}

impl LocalClock for ControlledClock {
    fn sample(&self) -> Result<ClockSample, ClockError> {
        if !self.available.load(Ordering::SeqCst) {
            return Err(ClockError::Unavailable);
        }
        Ok(ClockSample::trusted(
            self.unix_seconds.load(Ordering::SeqCst),
        ))
    }
}

fn controlled_profiles() -> (Profiles, Arc<ControlledClock>) {
    controlled_profiles_with_parameters(LifecycleParameters::default())
}

fn controlled_profiles_with_parameters(
    parameters: LifecycleParameters,
) -> (Profiles, Arc<ControlledClock>) {
    let now = SystemClock.sample().expect("system clock").unix_seconds();
    let clock = Arc::new(ControlledClock::new(now));
    (
        profiles_with_clock_and_parameters(clock.clone(), parameters),
        clock,
    )
}

struct RawClient {
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    send_request: h3::client::SendRequest<OpenStreams, Bytes>,
    driver_task: JoinHandle<Result<(), ConnectionError>>,
}

impl RawClient {
    async fn close(self) {
        self.connection
            .close(quinn::VarInt::from_u32(0), b"test complete");
        self.driver_task.abort();
        let _ = self.driver_task.await;
        self.endpoint.wait_idle().await;
    }
}

async fn connect_raw(
    rendezvous: &RendezvousContext,
    profiles: &Profiles,
) -> Result<RawClient, TunnelError> {
    let config = client_config(rendezvous, profiles.operator.clone(), &profiles.grant)?;
    let endpoint = quinn::Endpoint::client("0.0.0.0:0".parse()?)?;
    let connection = endpoint
        .connect_with(config, rendezvous.address(), rendezvous.server_name())?
        .await?;
    let (mut driver, send_request) = h3::client::new(H3Connection::new(connection.clone())).await?;
    let driver_task = tokio::spawn(async move {
        Err::<(), ConnectionError>(std::future::poll_fn(|context| driver.poll_close(context)).await)
    });
    Ok(RawClient {
        endpoint,
        connection,
        send_request,
        driver_task,
    })
}

struct OpeningMaterial {
    bootstrap: RendezvousBootstrap,
    context: Vec<u8>,
    exporter: [u8; 32],
    operator_sent: i64,
}

fn opening_material(
    profiles: &Profiles,
    rendezvous: &RendezvousContext,
    connection: &quinn::Connection,
) -> Result<OpeningMaterial, TunnelError> {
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
        .ok_or(TunnelFailure::ClockUnavailable)?;
    Ok(OpeningMaterial {
        bootstrap,
        context,
        exporter,
        operator_sent,
    })
}

async fn send_stage_one(
    raw: &mut RawClient,
    rendezvous: &RendezvousContext,
    material: &OpeningMaterial,
    profiles: &Profiles,
) -> Result<(i64, i64, i64), TunnelError> {
    let stage_one = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        1,
        &stage1_fields(material.operator_sent),
    )?;
    let mut stream = raw
        .send_request
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!("https://{}{TIME_PATH}", rendezvous.server_name()))
                .header(
                    SESSION_NONCE_HEADER,
                    encode_hex(&material.bootstrap.session_nonce()[..]),
                )
                .header(
                    BOOTSTRAP_DIGEST_HEADER,
                    encode_hex(&material.bootstrap.sha256()?[..]),
                )
                .header(SESSION_PROOF_HEADER, encode_hex(&stage_one))
                .header(
                    TIME_OPERATOR_SENT_HEADER,
                    material.operator_sent.to_string(),
                )
                .body(())?,
        )
        .await?;
    stream.finish().await?;
    let response = stream.recv_response().await?;
    if response.status() != http::StatusCode::OK {
        return Err(TunnelFailure::InvalidNegotiation.into());
    }
    let endpoint_received = response
        .headers()
        .get(TIME_ENDPOINT_RECEIVED_HEADER)
        .ok_or(TunnelFailure::InvalidNegotiation)?
        .to_str()?
        .parse::<i64>()?;
    let endpoint_sent = response
        .headers()
        .get(TIME_ENDPOINT_SENT_HEADER)
        .ok_or(TunnelFailure::InvalidNegotiation)?
        .to_str()?
        .parse::<i64>()?;
    let lifetime = response
        .headers()
        .get(TIME_LIFETIME_HEADER)
        .ok_or(TunnelFailure::InvalidNegotiation)?
        .to_str()?
        .parse::<i64>()?;
    let _ = collect_client_body(&mut stream).await?;
    Ok((endpoint_received, endpoint_sent, lifetime))
}

async fn send_stage_one_without_response(
    raw: &mut RawClient,
    rendezvous: &RendezvousContext,
    material: &OpeningMaterial,
    profiles: &Profiles,
) -> Result<(), TunnelError> {
    let stage_one = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        1,
        &stage1_fields(material.operator_sent),
    )?;
    let mut stream = raw
        .send_request
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!("https://{}{TIME_PATH}", rendezvous.server_name()))
                .header(
                    SESSION_NONCE_HEADER,
                    encode_hex(&material.bootstrap.session_nonce()[..]),
                )
                .header(
                    BOOTSTRAP_DIGEST_HEADER,
                    encode_hex(&material.bootstrap.sha256()?[..]),
                )
                .header(SESSION_PROOF_HEADER, encode_hex(&stage_one))
                .header(
                    TIME_OPERATOR_SENT_HEADER,
                    material.operator_sent.to_string(),
                )
                .body(())?,
        )
        .await?;
    stream.finish().await?;
    let _ = stream.recv_response().await;
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "test helper mirrors the confirmation header fields"
)]
async fn send_confirm(
    raw: &mut RawClient,
    rendezvous: &RendezvousContext,
    endpoint_received: i64,
    endpoint_sent: i64,
    operator_received: i64,
    operator_sent: i64,
    lifetime: i64,
    proof: String,
) -> Result<(), TunnelError> {
    let mut confirm = raw
        .send_request
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "https://{}{TIME_CONFIRM_PATH}",
                    rendezvous.server_name()
                ))
                .header(SESSION_PROOF_HEADER, proof)
                .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
                .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
                .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
                .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
                .header(TIME_LIFETIME_HEADER, lifetime.to_string())
                .body(())?,
        )
        .await?;
    confirm.finish().await?;
    let _ = confirm.recv_response().await;
    Ok(())
}

fn spawn_server_accept(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    rendezvous: &RendezvousContext,
) -> (
    JoinHandle<Result<PortalServerSession, TunnelError>>,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
) {
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    let publication = publications
        .register(rendezvous.clone(), profiles.grant.clone())
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let (proceed_sender, proceed_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
        let incoming = listener.accept().await?;
        let _ = ready_sender.send(());
        proceed_receiver.await.expect("server proceed");
        PortalServerSession::accept(incoming, channel(), publications).await
    });
    (server_task, ready_receiver, proceed_sender)
}

fn tunnel_failure(error: &TunnelError) -> TunnelFailure {
    *error
        .downcast_ref::<TunnelFailure>()
        .expect("expected a typed tunnel failure")
}

fn close_signature(error: quinn::ConnectionError) -> (u64, Vec<u8>) {
    match error {
        quinn::ConnectionError::ApplicationClosed(close) => {
            (close.error_code.into_inner(), close.reason.to_vec())
        }
        other => panic!("expected a peer application close, got {other:?}"),
    }
}

fn assert_generic_close(error: quinn::ConnectionError) -> (u64, Vec<u8>) {
    let signature = close_signature(error);
    assert_eq!(signature.0, 0x100);
    assert_eq!(signature.1, b"tunnel negotiation failed");
    signature
}

fn action_request(action: &ActionValidity, proof: &str) -> Request<()> {
    Request::builder()
        .method("POST")
        .uri("https://endpoint.test/app")
        .header(SESSION_PROOF_HEADER, proof)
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
        .expect("action request")
}

fn action_request_with_headers(headers: &HeaderMap) -> Request<()> {
    let mut request = Request::builder()
        .method("POST")
        .uri("https://endpoint.test/app")
        .body(())
        .expect("action request");
    *request.headers_mut() = headers.clone();
    request
}

async fn probe_server_finish(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    nonce: u8,
    termination_code: Option<u64>,
    normalize: bool,
) -> Result<Option<u64>, TunnelError> {
    let (mut client, mut server) = open_pair(listener, profiles, nonce).await?;
    let window = client.agreement().action_window()?;
    let action = ActionValidity::new(
        "termination-probe",
        1,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let target_proof = client.action_proof_hex(&action)?;
    let mut target_client_stream = client
        .send_request(action_request(&action, &target_proof))
        .await?;
    let mut target_request = server
        .next_request()
        .await?
        .ok_or(TunnelFailure::InvalidNegotiation)?;
    target_request
        .stream
        .send_response(http::Response::builder().status(200).body(())?)
        .await?;
    if let Some(code) = termination_code {
        let code = h3::error::Code::from(code);
        target_client_stream.stop_sending(code);
        target_client_stream.stop_stream(code);

        let control_action = ActionValidity::new(
            "termination-control",
            2,
            client.session_nonce(),
            window.earliest_millis(),
            window.latest_millis(),
        )?;
        let control_proof = client.action_proof_hex(&control_action)?;
        let mut control_client_stream = client
            .send_request(action_request(&control_action, &control_proof))
            .await?;
        control_client_stream.finish().await?;
        let mut control_request = server
            .next_request()
            .await?
            .ok_or(TunnelFailure::InvalidNegotiation)?;
        control_request
            .stream
            .send_response(http::Response::builder().status(200).body(())?)
            .await?;
        control_request.stream.finish().await?;
    } else {
        target_client_stream.finish().await?;
    }
    drop(target_client_stream);
    let result = if !normalize && termination_code.is_some() {
        target_request
            .stream
            .send_data(Bytes::from_static(b"probe"))
            .await
    } else if normalize {
        portal::finish_server_stream(&mut target_request.stream).await
    } else {
        target_request.stream.finish().await
    };
    let observed = match result {
        Ok(()) => None,
        Err(h3::error::StreamError::RemoteTerminate { code, .. }) => Some(code.value()),
        Err(error) => return Err(format!("unexpected stream error: {error}").into()),
    };
    client.finish().await?;
    Ok(observed)
}

#[tokio::test(start_paused = true)]
async fn idle_confirmation_expires_at_handshake_budget_and_closes_connection(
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
        21,
    );
    let (server_task, ready_receiver, proceed_sender) =
        spawn_server_accept(listener, &profiles, &rendezvous);
    let mut raw = connect_raw(&rendezvous, &profiles).await?;
    ready_receiver.await.expect("server ready");
    proceed_sender.send(()).expect("server proceed");
    let material = opening_material(&profiles, &rendezvous, &raw.connection)?;
    send_stage_one(&mut raw, &rendezvous, &material, &profiles).await?;

    tokio::time::advance(Duration::from_secs(
        profiles.endpoint.parameters().handshake_budget_seconds(),
    ))
    .await;

    let result = server_task.await.expect("server join");
    let error = match result {
        Ok(_) => panic!("idle confirmation unexpectedly completed"),
        Err(error) => error,
    };
    assert_eq!(
        tunnel_failure(&error),
        TunnelFailure::HandshakeBudgetExceeded
    );
    assert_generic_close(raw.connection.closed().await);
    raw.close().await;
    Ok(())
}

#[tokio::test]
async fn zero_connection_deadline_rejects_before_opening_exchange(
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (profiles, clock) = controlled_profiles();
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
        22,
    );
    let (server_task, ready_receiver, proceed_sender) =
        spawn_server_accept(listener, &profiles, &rendezvous);
    let mut raw = connect_raw(&rendezvous, &profiles).await?;
    let material = opening_material(&profiles, &rendezvous, &raw.connection)?;
    ready_receiver.await.expect("server ready");
    clock.set(clock.now() + 10_000_000);
    proceed_sender.send(()).expect("server proceed");
    send_stage_one_without_response(&mut raw, &rendezvous, &material, &profiles).await?;

    let result = server_task.await.expect("server join");
    let error = match result {
        Ok(_) => panic!("expired connection deadline was accepted"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::DeadlineExceeded);
    assert_generic_close(raw.connection.closed().await);
    raw.close().await;
    Ok(())
}

#[tokio::test]
async fn unavailable_clock_rejects_before_opening_exchange(
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (profiles, clock) = controlled_profiles();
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
        23,
    );
    let (server_task, ready_receiver, proceed_sender) =
        spawn_server_accept(listener, &profiles, &rendezvous);
    let mut raw = connect_raw(&rendezvous, &profiles).await?;
    let material = opening_material(&profiles, &rendezvous, &raw.connection)?;
    ready_receiver.await.expect("server ready");
    clock.set_unavailable();
    proceed_sender.send(()).expect("server proceed");
    send_stage_one_without_response(&mut raw, &rendezvous, &material, &profiles).await?;

    let result = server_task.await.expect("server join");
    let error = match result {
        Ok(_) => panic!("unavailable clock was accepted"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::ClockUnavailable);
    assert_generic_close(raw.connection.closed().await);
    raw.close().await;
    Ok(())
}

#[tokio::test]
async fn expired_clock_closes_connection_before_action_release(
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (profiles, clock) = controlled_profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (mut client, mut server) = open_pair(listener, &profiles, 24).await?;
    let window = client.agreement().action_window()?;
    let action = ActionValidity::new(
        "expired-clock",
        1,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let proof = client.action_proof_hex(&action)?;
    let request = Request::builder()
        .method("POST")
        .uri("https://endpoint.test/app")
        .header(SESSION_PROOF_HEADER, proof)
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
        .body(())?;
    let mut stream = client.send_request(request).await?;
    clock.set(clock.now() + 10_000_000);
    let server_task = tokio::spawn(async move { server.next_request().await });
    let _ = stream.finish().await;
    let result = server_task.await.expect("server join");
    let error = match result {
        Ok(_) => panic!("expired action was released"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::DeadlineExceeded);
    assert!(stream.recv_response().await.is_err());
    client.finish().await?;
    Ok(())
}

async fn run_confirm_failure(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    nonce: u8,
    changed_timestamp: bool,
) -> Result<((u64, Vec<u8>), TunnelFailure), Box<dyn Error + Send + Sync>> {
    let rendezvous = rendezvous(profiles, listener.local_addr()?.to_string(), nonce);
    let (server_task, ready_receiver, proceed_sender) =
        spawn_server_accept(listener, profiles, &rendezvous);
    let mut raw = connect_raw(&rendezvous, profiles).await?;
    ready_receiver.await.expect("server ready");
    proceed_sender.send(()).expect("server proceed");
    let material = opening_material(profiles, &rendezvous, &raw.connection)?;
    let (endpoint_received, endpoint_sent, endpoint_lifetime) =
        send_stage_one(&mut raw, &rendezvous, &material, profiles).await?;
    let operator_received = profiles
        .operator
        .trusted_time()?
        .checked_mul(1_000)
        .ok_or(TunnelFailure::ClockUnavailable)?;
    let operator_sent = if changed_timestamp {
        material
            .operator_sent
            .checked_add(1)
            .ok_or(TunnelFailure::ClockUnavailable)?
    } else {
        material.operator_sent
    };
    let valid_proof = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        3,
        &stage3_fields(
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            endpoint_lifetime,
        ),
    )?;
    let proof = if changed_timestamp {
        encode_hex(&valid_proof)
    } else {
        let mut invalid = encode_hex(&valid_proof);
        let last = invalid.pop().expect("proof hex");
        invalid.push(if last == '0' { '1' } else { '0' });
        invalid
    };
    send_confirm(
        &mut raw,
        &rendezvous,
        endpoint_received,
        endpoint_sent,
        operator_received,
        operator_sent,
        endpoint_lifetime,
        proof,
    )
    .await?;
    let result = server_task.await.expect("server join");
    let error = match result {
        Ok(_) => panic!("failed confirmation was accepted"),
        Err(error) => error,
    };
    let local_error = tunnel_failure(&error);
    let close = assert_generic_close(raw.connection.closed().await);
    raw.close().await;
    Ok((close, local_error))
}

#[tokio::test]
async fn confirmation_lifetime_above_endpoint_offer_is_rejected(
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
        53,
    );
    let (server_task, ready_receiver, proceed_sender) =
        spawn_server_accept(listener, &profiles, &rendezvous);
    let mut raw = connect_raw(&rendezvous, &profiles).await?;
    ready_receiver.await.expect("server ready");
    proceed_sender.send(()).expect("server proceed");
    let material = opening_material(&profiles, &rendezvous, &raw.connection)?;
    let (endpoint_received, endpoint_sent, lifetime_offer) =
        send_stage_one(&mut raw, &rendezvous, &material, &profiles).await?;
    let chosen_lifetime = lifetime_offer.checked_add(1).ok_or("lifetime overflow")?;
    let operator_received = profiles
        .operator
        .trusted_time()?
        .checked_mul(1_000)
        .ok_or(TunnelFailure::ClockUnavailable)?;
    let proof = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        3,
        &stage3_fields(
            material.operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            chosen_lifetime,
        ),
    )?;
    send_confirm(
        &mut raw,
        &rendezvous,
        endpoint_received,
        endpoint_sent,
        operator_received,
        material.operator_sent,
        chosen_lifetime,
        encode_hex(&proof),
    )
    .await?;
    let result = server_task.await.expect("server join");
    let error = match result {
        Ok(_) => panic!("a lifetime above the endpoint offer was accepted"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::InvalidNegotiation);
    assert_generic_close(raw.connection.closed().await);
    raw.close().await;
    Ok(())
}

#[tokio::test]
async fn confirmation_failures_share_a_generic_wire_close(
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
    let changed = run_confirm_failure(listener.clone(), &profiles, 25, true).await?;
    let wrong_proof = run_confirm_failure(listener, &profiles, 26, false).await?;
    assert_eq!(changed.0, wrong_proof.0);
    assert_eq!(changed.1, TunnelFailure::InvalidNegotiation);
    assert_eq!(wrong_proof.1, TunnelFailure::ChannelBindingFailed);
    Ok(())
}

#[tokio::test]
async fn action_stream_opened_before_confirmation_is_rejected(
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
        27,
    );
    let (server_task, ready_receiver, proceed_sender) =
        spawn_server_accept(listener, &profiles, &rendezvous);
    let mut raw = connect_raw(&rendezvous, &profiles).await?;
    ready_receiver.await.expect("server ready");
    proceed_sender.send(()).expect("server proceed");
    let material = opening_material(&profiles, &rendezvous, &raw.connection)?;
    let (endpoint_received, endpoint_sent, endpoint_lifetime) =
        send_stage_one(&mut raw, &rendezvous, &material, &profiles).await?;
    let operator_received = profiles
        .operator
        .trusted_time()?
        .checked_mul(1_000)
        .ok_or(TunnelFailure::ClockUnavailable)?;
    let agreement = WakeTimeAgreement::negotiate(
        material.bootstrap.session_nonce(),
        material.operator_sent,
        endpoint_received,
        endpoint_sent,
        operator_received,
        portal::DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS,
        endpoint_lifetime as u64,
    )?;
    let window = agreement.action_window()?;
    let action = ActionValidity::new(
        "speculative",
        1,
        material.bootstrap.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let action_fields = portal::stage5_fields(
        action.action_id(),
        action.sequence(),
        action.not_before_millis(),
        action.expires_at_millis(),
    )?;
    let action_proof = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        5,
        &action_fields,
    )?;
    let mut action_stream = raw
        .send_request
        .send_request(
            Request::builder()
                .method("POST")
                .uri("https://endpoint.test/app")
                .header(SESSION_PROOF_HEADER, encode_hex(&action_proof))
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
                .body(())?,
        )
        .await?;
    action_stream.finish().await?;
    let stage_three = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        3,
        &stage3_fields(
            material.operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            endpoint_lifetime,
        ),
    )?;
    send_confirm(
        &mut raw,
        &rendezvous,
        endpoint_received,
        endpoint_sent,
        operator_received,
        material.operator_sent,
        endpoint_lifetime,
        encode_hex(&stage_three),
    )
    .await?;
    let result = server_task.await.expect("server join");
    let rejected = match result {
        Err(error) => {
            assert_eq!(tunnel_failure(&error), TunnelFailure::InvalidNegotiation);
            true
        }
        Ok(mut server) => match server.next_request().await {
            Ok(Some(_)) => false,
            Ok(None) | Err(_) => true,
        },
    };
    raw.close().await;
    assert!(rejected, "a speculative action stream was released");
    Ok(())
}

#[tokio::test]
async fn action_proof_replay_on_another_connection_is_rejected() -> Result<(), TunnelError> {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (mut first_client, mut first_server) = open_pair(listener.clone(), &profiles, 41).await?;
    let first_window = first_client.agreement().action_window()?;
    let action = ActionValidity::new(
        "cross-connection",
        5,
        first_client.session_nonce(),
        first_window.earliest_millis(),
        first_window.latest_millis(),
    )?;
    let first_request = action_request(&action, &first_client.action_proof_hex(&action)?);
    let action_headers = first_request.headers().clone();
    let mut first_stream = first_client.send_request(first_request).await?;
    first_stream.finish().await?;
    let released = first_server
        .next_request()
        .await?
        .expect("first connection action");
    assert_eq!(released.action.action_id(), action.action_id());

    let (mut second_client, mut second_server) = open_pair(listener, &profiles, 42).await?;
    let replay_request = action_request_with_headers(&action_headers);
    let mut replay_stream = second_client.send_request(replay_request).await?;
    replay_stream.finish().await?;
    let replay_result = second_server.next_request().await;
    let error = match replay_result {
        Err(error) => error,
        Ok(Some(_)) => panic!("cross-connection replay was released"),
        Ok(None) => panic!("cross-connection replay ended the session"),
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::ChannelBindingFailed);

    first_client.finish().await?;
    second_client.finish().await?;
    Ok(())
}

#[tokio::test]
async fn repeated_actions_and_non_monotonic_sequences_are_released() -> Result<(), TunnelError> {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (mut client, mut server) = open_pair(listener, &profiles, 43).await?;
    let window = client.agreement().action_window()?;
    let first_action = ActionValidity::new(
        "repeatable",
        5,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let first_headers = action_request(&first_action, &client.action_proof_hex(&first_action)?)
        .headers()
        .clone();
    for expected_sequence in [5, 5] {
        let mut stream = client
            .send_request(action_request_with_headers(&first_headers))
            .await?;
        stream.finish().await?;
        let released = server.next_request().await?.expect("repeated action");
        assert_eq!(released.action.sequence(), expected_sequence);
    }

    let second_action = ActionValidity::new(
        "repeatable",
        3,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let second_proof = client.action_proof_hex(&second_action)?;
    let mut stream = client
        .send_request(action_request(&second_action, &second_proof))
        .await?;
    stream.finish().await?;
    let released = server.next_request().await?.expect("non-monotonic action");
    assert_eq!(released.action.sequence(), 3);

    client.finish().await?;
    Ok(())
}

#[tokio::test]
async fn server_finish_maps_real_h3_quinn_stream_termination() -> Result<(), TunnelError> {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );

    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 44, None, false).await?,
        None
    );
    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 45, None, true).await?,
        None
    );
    let no_error = h3::error::Code::H3_NO_ERROR.value();
    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 46, Some(no_error), false).await?,
        Some(no_error)
    );
    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 47, Some(no_error), true).await?,
        None
    );
    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 48, Some(0), false).await?,
        Some(0)
    );
    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 49, Some(0), true).await?,
        None
    );
    let cancelled = h3::error::Code::H3_REQUEST_CANCELLED.value();
    assert_eq!(
        probe_server_finish(listener.clone(), &profiles, 50, Some(cancelled), false).await?,
        Some(cancelled)
    );
    assert_eq!(
        probe_server_finish(listener, &profiles, 51, Some(cancelled), true).await?,
        None
    );
    Ok(())
}

fn channel() -> PortalChannel {
    PortalChannel::new("tunnel-test", "portal.tunnel.test", [0x5a; 32], 1).expect("channel")
}

fn rendezvous(_profiles: &Profiles, address: String, nonce: u8) -> RendezvousContext {
    RendezvousContext::new_with_nonce(address, "endpoint.test", [nonce; 32]).expect("rendezvous")
}

fn discovery_handle(profiles: &Profiles, rendezvous: &RendezvousContext) -> AuthenticatedDiscovery {
    let endpoint = BoardEndpoint::from_index(0).expect("board endpoint");
    let packet =
        PortalChannelCodec::for_endpoint(profiles.endpoint.clone(), profiles.grant.clone())
            .expect("endpoint codec")
            .seal(endpoint, 0, 0, rendezvous)
            .expect("discovery packet");
    let peer_policy = profiles
        .operator
        .peer_policy(rendezvous.server_name())
        .expect("peer policy")
        .clone();
    PortalChannelCodec::for_operator(
        profiles.operator.clone(),
        profiles.grant.clone(),
        peer_policy,
    )
    .expect("operator codec")
    .decode_with_generation(endpoint, &packet)
    .expect("authenticated discovery")
    .expect("discovery candidate")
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
    let publication = publications
        .register(server_rendezvous.clone(), server_grant)
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
        let _ = ready_sender.send(());
        let incoming = listener.accept().await?;
        let client_leaf = incoming.peer_leaf_public_key().to_vec();
        let server = PortalServerSession::accept(incoming, server_channel, publications).await?;
        Ok::<_, TunnelError>((client_leaf, server))
    });
    ready_receiver.await.expect("listener task ready");
    let client = PortalClientSession::connect(
        discovery_handle(profiles, &rendezvous),
        channel(),
        profiles.operator.clone(),
        profiles.grant.clone(),
    )
    .await?;
    let (_, server) = server_task.await.expect("server task join")?;
    Ok((client, server))
}

fn replacement_endpoint_profile(profiles: &Profiles) -> Arc<PortalTrustProfile> {
    let peer_policy = profiles
        .endpoint
        .peer_policy("endpoint.test")
        .expect("endpoint peer policy")
        .clone();
    let operator_policy = profiles
        .endpoint
        .operator_policy(profiles.grant.operator_identity_digest())
        .expect("operator policy")
        .clone();
    profiles
        .endpoint_minted
        .profile_builder("endpoint.test")
        .expect("replacement endpoint builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer_policy)
        .operator_policy(operator_policy)
        .channel_grant(profiles.grant.clone())
        .build()
        .expect("replacement endpoint profile")
}

async fn open_pair_with_registry(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    nonce: u8,
) -> Result<
    (
        PortalClientSession,
        PortalServerSession,
        PublicationRegistry,
    ),
    TunnelError,
> {
    let rendezvous = rendezvous(profiles, listener.local_addr()?.to_string(), nonce);
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    let publication = publications.register(rendezvous.clone(), profiles.grant.clone())?;
    let registry_for_server = publications.clone();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
        let incoming = listener.accept().await?;
        PortalServerSession::accept(incoming, channel(), registry_for_server).await
    });
    let client = PortalClientSession::connect(
        discovery_handle(profiles, &rendezvous),
        channel(),
        profiles.operator.clone(),
        profiles.grant.clone(),
    )
    .await?;
    let server = server_task.await.expect("server task join")?;
    Ok((client, server, publications))
}

#[tokio::test(start_paused = true)]
async fn negotiated_lifetime_keeps_a_ten_minute_tunnel_live_after_thirty_seconds(
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let parameters =
        LifecycleParameters::new(3_600, 86_400, 3_600, 30, 600, 30, 64, 64, 4_096, 256)?;
    let (profiles, clock) = controlled_profiles_with_parameters(parameters);
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (mut client, mut server) = open_pair(listener, &profiles, 52).await?;
    assert_eq!(
        client.agreement().valid_until_shared_millis(),
        server.agreement().valid_until_shared_millis()
    );

    tokio::time::advance(Duration::from_secs(31)).await;
    clock.set(clock.now() + 31);
    let window = client.agreement().action_window()?;
    let action = ActionValidity::new(
        "after-thirty-seconds",
        1,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let proof = client.action_proof_hex(&action)?;
    let mut client_stream = client.send_request(action_request(&action, &proof)).await?;
    client_stream.finish().await?;
    let mut server_request = server
        .next_request()
        .await?
        .ok_or(TunnelFailure::InvalidNegotiation)?;
    server_request
        .stream
        .send_response(http::Response::builder().status(200).body(())?)
        .await?;
    server_request.stream.finish().await?;
    let _ = client_stream.recv_response().await?;
    assert!(
        client.agreement().valid_until_shared_millis() > clock.now() * 1_000,
        "the agreement expired before the 31-second action"
    );
    client.finish().await?;
    Ok(())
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
        discovery_handle(&profiles, &rendezvous),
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
        5,
    );
    let registry = PublicationRegistry::new(profiles.endpoint.clone());
    let publication = registry
        .register(rendezvous.clone(), profiles.grant.clone())
        .expect("publication");
    drop(publication);
    assert!(matches!(
        registry.lookup(
            &rendezvous.session_nonce().try_into().expect("nonce"),
            profiles.grant.operator_identity_digest(),
        ),
        Err(portal::DiscoveryError::PublicationInactive)
    ));

    let listener_for_server = listener.clone();
    let registry_for_server = registry.clone();
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _ = ready_sender.send(());
        let incoming = listener_for_server.accept().await?;
        PortalServerSession::accept(incoming, channel(), registry_for_server).await
    });
    ready_receiver.await.expect("server ready");
    let result = PortalClientSession::connect(
        discovery_handle(&profiles, &rendezvous),
        channel(),
        profiles.operator,
        profiles.grant,
    )
    .await;
    assert!(result.is_err());
    assert!(server_task.await.expect("server join").is_err());
}

#[tokio::test]
async fn discovery_handle_with_a_mismatched_peer_digest_is_rejected() {
    let profiles = profiles();
    let rendezvous = rendezvous(&profiles, "127.0.0.1:4545".to_owned(), 6);
    let mut discovery = discovery_handle(&profiles, &rendezvous);
    discovery.peer_policy = PeerPolicy::new(
        "endpoint.test",
        [0x99; 32],
        profiles.endpoint_minted.discovery_encryption_public_key(),
        profiles.endpoint_minted.discovery_verification_public_key(),
        vec![profiles.grant.selector_for_policy()],
    )
    .expect("mismatched peer policy");

    let result =
        PortalClientSession::connect(discovery, channel(), profiles.operator, profiles.grant).await;
    let error = match result {
        Ok(_) => panic!("mismatched discovery should fail before transport"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::PeerNotAuthorized);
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
    let publication = publications
        .register(server_rendezvous.clone(), profiles.grant.clone())
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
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
async fn retirement_between_stage_one_and_confirmation_prevents_ready_tunnel(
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
        60,
    );
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    let publication = publications
        .register(rendezvous.clone(), profiles.grant.clone())
        .expect("publication");
    let registry_for_server = publications.clone();
    let listener_for_server = listener.clone();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
        let incoming = listener_for_server.accept().await?;
        PortalServerSession::accept(incoming, channel(), registry_for_server).await
    });
    let mut raw = connect_raw(&rendezvous, &profiles).await?;
    let material = opening_material(&profiles, &rendezvous, &raw.connection)?;
    let (endpoint_received, endpoint_sent, lifetime) =
        send_stage_one(&mut raw, &rendezvous, &material, &profiles).await?;
    let nonce: [u8; 32] = rendezvous.session_nonce().try_into().expect("nonce");
    assert!(publications.retire(&nonce));
    let operator_received = profiles
        .operator
        .trusted_time()?
        .checked_mul(1_000)
        .ok_or(TunnelFailure::ClockUnavailable)?;
    let proof = profiles.grant.mac_capability().proof(
        &material.exporter,
        &material.context,
        3,
        &stage3_fields(
            material.operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            lifetime,
        ),
    )?;
    send_confirm(
        &mut raw,
        &rendezvous,
        endpoint_received,
        endpoint_sent,
        operator_received,
        material.operator_sent,
        lifetime,
        encode_hex(&proof),
    )
    .await?;
    let result = server_task.await.expect("server join");
    assert!(result.is_err());
    assert_generic_close(raw.connection.closed().await);
    raw.close().await;
    Ok(())
}

#[tokio::test]
async fn client_lifecycle_failures_close_the_transport() -> Result<(), TunnelError> {
    let (profiles, clock) = controlled_profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (action_client, mut action_server) = open_pair(listener.clone(), &profiles, 61).await?;
    let action_window = action_client.agreement().action_window()?;
    let action = ActionValidity::new(
        "client-lifecycle-action",
        1,
        action_client.session_nonce(),
        action_window.earliest_millis(),
        action_window.latest_millis(),
    )?;
    let original_time = clock.now();
    clock.set(original_time + 10_000_000);
    let error = action_client
        .action_proof_hex(&action)
        .expect_err("expired action proof should fail");
    assert_eq!(tunnel_failure(&error), TunnelFailure::DeadlineExceeded);
    clock.set(original_time);
    assert!(!matches!(action_server.next_request().await, Ok(Some(_))));
    action_client.finish().await?;

    let (mut request_client, mut request_server) = open_pair(listener, &profiles, 62).await?;
    let request_window = request_client.agreement().action_window()?;
    let request_action = ActionValidity::new(
        "client-lifecycle-request",
        2,
        request_client.session_nonce(),
        request_window.earliest_millis(),
        request_window.latest_millis(),
    )?;
    let request = action_request(
        &request_action,
        &request_client.action_proof_hex(&request_action)?,
    );
    clock.set(original_time + 10_000_000);
    let error = match request_client.send_request(request).await {
        Ok(_) => panic!("expired request should fail"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::DeadlineExceeded);
    clock.set(original_time);
    assert!(!matches!(request_server.next_request().await, Ok(Some(_))));
    request_client.finish().await?;
    Ok(())
}

#[tokio::test]
async fn server_finish_closes_the_transport_normally() -> Result<(), TunnelError> {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (mut client, server) = open_pair(listener, &profiles, 63).await?;
    server.finish().await?;
    let window = client.agreement().action_window()?;
    let action = ActionValidity::new(
        "server-finished",
        1,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let proof = client.action_proof_hex(&action)?;
    let mut stream = client.send_request(action_request(&action, &proof)).await?;
    stream.finish().await?;
    assert!(stream.recv_response().await.is_err());
    client.finish().await?;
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
        wrong_endpoint.identity_certificate_digest(),
    )
    .expect("wrong grant");
    let wrong_selector = wrong_grant.selector_for_policy();
    let wrong_peer = PeerPolicy::new(
        "endpoint.test",
        wrong_endpoint.identity_certificate_digest(),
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
    let result = PortalClientSession::connect(
        discovery_handle(&profiles, &rendezvous),
        channel(),
        profiles.operator,
        profiles.grant,
    )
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
        4,
    );
    let server_listener = listener.clone();
    let server_rendezvous = rendezvous.clone();
    let server_grant = profiles.grant.clone();
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    let publication = publications
        .register(server_rendezvous.clone(), server_grant)
        .expect("publication");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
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
                .header(
                    SESSION_NONCE_HEADER,
                    encode_hex(&bootstrap.session_nonce()[..]),
                )
                .header(BOOTSTRAP_DIGEST_HEADER, encode_hex(&bootstrap.sha256()?))
                .header(SESSION_PROOF_HEADER, encode_hex(&stage_one))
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
    let endpoint_lifetime = response
        .headers()
        .get(TIME_LIFETIME_HEADER)
        .ok_or("missing lifetime")?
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
            endpoint_lifetime,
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
                .header(SESSION_PROOF_HEADER, encode_hex(&stage_three))
                .header(TIME_OPERATOR_SENT_HEADER, changed_operator_sent.to_string())
                .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
                .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
                .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
                .header(TIME_LIFETIME_HEADER, endpoint_lifetime.to_string())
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

#[tokio::test]
async fn profile_replacement_retires_ready_bindings_and_old_arcs() -> Result<(), TunnelError> {
    let profiles = profiles();
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let (mut client, mut server, registry) =
        open_pair_with_registry(listener, &profiles, 64).await?;
    registry.replace_profile(replacement_endpoint_profile(&profiles));

    let window = client.agreement().action_window()?;
    let action = ActionValidity::new(
        "retired-profile",
        1,
        client.session_nonce(),
        window.earliest_millis(),
        window.latest_millis(),
    )?;
    let proof = client.action_proof_hex(&action)?;
    let mut stream = client.send_request(action_request(&action, &proof)).await?;
    stream.finish().await?;
    let error = match server.next_request().await {
        Ok(_) => panic!("retired profile released an action"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::PublicationInactive);
    drop(stream);
    client.finish().await?;

    let old_registry = PublicationRegistry::new(profiles.endpoint.clone());
    let old_rendezvous = rendezvous(&profiles, "127.0.0.1:4545".to_owned(), 65);
    assert!(old_registry
        .register(old_rendezvous, profiles.grant.clone())
        .is_err());
    Ok(())
}

#[tokio::test]
async fn active_len_retires_expired_publications() {
    let profiles = profiles();
    let registry = PublicationRegistry::new(profiles.endpoint.clone());
    let expired_at = std::time::Instant::now() - Duration::from_secs(3_601);
    let rendezvous = rendezvous(&profiles, "127.0.0.1:4546".to_owned(), 66);
    registry
        .register_at(rendezvous, profiles.grant.clone(), expired_at)
        .expect("expired publication registration");
    assert_eq!(registry.active_len(), 0);
}

#[tokio::test]
async fn pending_verification_cap_returns_capacity_exceeded() -> Result<(), TunnelError> {
    let parameters =
        LifecycleParameters::new(3_600, 86_400, 3_600, 30, 3_600, 30, 64, 64, 4_096, 1)
            .expect("parameters");
    let (profiles, _) = controlled_profiles_with_parameters(parameters);
    let listener = Arc::new(
        PortalListener::bind(
            profiles.endpoint.clone(),
            "endpoint.test",
            "127.0.0.1:0".parse().expect("address"),
        )
        .expect("listener"),
    );
    let first_listener = listener.clone();
    let first_accept = tokio::spawn(async move { first_listener.accept().await });
    let first_rendezvous = rendezvous(&profiles, listener.local_addr()?.to_string(), 67);
    let first_raw = connect_raw(&first_rendezvous, &profiles).await?;
    let first_incoming = first_accept.await.expect("first accept join")?;

    let second_listener = listener.clone();
    let second_accept = tokio::spawn(async move { second_listener.accept().await });
    let second_rendezvous = rendezvous(&profiles, listener.local_addr()?.to_string(), 68);
    let second_raw = connect_raw(&second_rendezvous, &profiles).await;
    let result = second_accept.await.expect("second accept join");
    let error = match result {
        Ok(_) => panic!("pending verification admission unexpectedly succeeded"),
        Err(error) => error,
    };
    assert_eq!(tunnel_failure(&error), TunnelFailure::CapacityExceeded);
    drop(first_incoming);
    first_raw.close().await;
    if let Ok(second_raw) = second_raw {
        second_raw.close().await;
    }
    Ok(())
}
