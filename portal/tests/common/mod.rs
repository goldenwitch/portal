#![allow(dead_code, unused_imports)]

use std::{
    error::Error,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc,
    },
};

use bytes::Bytes;
use h3::error::ConnectionError;
use h3_quinn::{quinn, Connection as H3Connection, OpenStreams};
use http::{HeaderMap, Request};
use portal::{
    build_tunnel_context, client_config, collect_client_body, encode_hex, stage1_fields,
    stage3_fields, ActionValidity, AuthenticatedDiscovery, ChannelGrant, ClockError, ClockSample,
    DropspotEndpoint, DropspotPacket, LifecycleParameters, LocalClock, OperatorPolicy, PeerPolicy,
    PortalChannel, PortalChannelCodec, PortalClientSession, PortalListener, PortalServerSession,
    PortalTrustProfile, PublicationRegistry, RendezvousBootstrap, RendezvousContext, SystemClock,
    TunnelError, TunnelFailure, WakeTimeAgreement, BOOTSTRAP_DIGEST_HEADER, SESSION_NONCE_HEADER,
    SESSION_PROOF_HEADER, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER, TIME_LIFETIME_HEADER, TIME_OPERATOR_RECEIVED_HEADER,
    TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub struct Profiles {
    pub root: portal::mint::MintedRoot,
    pub endpoint_minted: portal::mint::MintedPortal,
    pub operator_minted: portal::mint::MintedPortal,
    pub endpoint: Arc<PortalTrustProfile>,
    pub operator: Arc<PortalTrustProfile>,
    pub grant: ChannelGrant,
}

pub fn profiles() -> Profiles {
    let clock: Arc<dyn LocalClock> = Arc::new(SystemClock);
    profiles_with_clock(clock)
}

pub fn profiles_with_clock(clock: Arc<dyn LocalClock>) -> Profiles {
    profiles_with_clock_and_parameters(clock, LifecycleParameters::default())
}

pub fn profiles_with_clock_and_parameters(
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

pub struct ControlledClock {
    unix_seconds: AtomicI64,
    available: AtomicBool,
}

impl ControlledClock {
    pub fn new(unix_seconds: i64) -> Self {
        Self {
            unix_seconds: AtomicI64::new(unix_seconds),
            available: AtomicBool::new(true),
        }
    }

    pub fn set(&self, unix_seconds: i64) {
        self.unix_seconds.store(unix_seconds, Ordering::SeqCst);
        self.available.store(true, Ordering::SeqCst);
    }

    pub fn set_unavailable(&self) {
        self.available.store(false, Ordering::SeqCst);
    }

    pub fn now(&self) -> i64 {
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

pub fn controlled_profiles() -> (Profiles, Arc<ControlledClock>) {
    controlled_profiles_with_parameters(LifecycleParameters::default())
}

pub fn controlled_profiles_with_parameters(
    parameters: LifecycleParameters,
) -> (Profiles, Arc<ControlledClock>) {
    let now = SystemClock.sample().expect("system clock").unix_seconds();
    let clock = Arc::new(ControlledClock::new(now));
    (
        profiles_with_clock_and_parameters(clock.clone(), parameters),
        clock,
    )
}

pub struct RawClient {
    pub endpoint: quinn::Endpoint,
    pub connection: quinn::Connection,
    pub send_request: h3::client::SendRequest<OpenStreams, Bytes>,
    pub driver_task: JoinHandle<Result<(), ConnectionError>>,
}

impl RawClient {
    pub async fn close(self) {
        self.connection
            .close(quinn::VarInt::from_u32(0), b"test complete");
        self.driver_task.abort();
        let _ = self.driver_task.await;
        self.endpoint.wait_idle().await;
    }
}

pub async fn connect_raw(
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

pub struct OpeningMaterial {
    pub bootstrap: RendezvousBootstrap,
    pub context: Vec<u8>,
    pub exporter: [u8; 32],
    pub operator_sent: i64,
}

pub fn opening_material(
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

pub async fn send_stage_one(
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

pub async fn send_stage_one_without_response(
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
pub async fn send_confirm(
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

pub fn channel() -> PortalChannel {
    PortalChannel::new("tunnel-test", "portal.tunnel.test", [0x5a; 32], 1).expect("channel")
}

pub fn rendezvous(_profiles: &Profiles, address: String, nonce: u8) -> RendezvousContext {
    RendezvousContext::new_with_nonce(address, "endpoint.test", [nonce; 32]).expect("rendezvous")
}

pub fn spawn_server_accept(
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

pub fn discovery_handle(
    profiles: &Profiles,
    rendezvous: &RendezvousContext,
) -> AuthenticatedDiscovery {
    let endpoint = DropspotEndpoint::from_index(0).expect("dropspot endpoint");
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

pub async fn open_pair(
    listener: Arc<PortalListener>,
    profiles: &Profiles,
    nonce: u8,
) -> Result<(PortalClientSession, PortalServerSession), TunnelError> {
    let rendezvous = rendezvous(profiles, listener.local_addr()?.to_string(), nonce);
    let server_rendezvous = rendezvous.clone();
    let server_channel = channel();
    let server_grant = profiles.grant.clone();
    let publications = PublicationRegistry::new(profiles.endpoint.clone());
    let publication = publications.register(server_rendezvous, server_grant)?;
    let (ready_sender, ready_receiver) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let _publication = publication;
        let _ = ready_sender.send(());
        let incoming = listener.accept().await?;
        PortalServerSession::accept(incoming, server_channel, publications).await
    });
    ready_receiver.await.expect("listener task ready");
    let client = PortalClientSession::connect(
        discovery_handle(profiles, &rendezvous),
        channel(),
        profiles.operator.clone(),
        profiles.grant.clone(),
    )
    .await?;
    let server = server_task.await.expect("server task join")?;
    Ok((client, server))
}

pub async fn open_pair_with_registry(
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

pub fn tunnel_failure(error: &TunnelError) -> TunnelFailure {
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

pub fn assert_generic_close(error: quinn::ConnectionError) -> (u64, Vec<u8>) {
    let signature = close_signature(error);
    assert_eq!(signature.0, 0x100);
    assert_eq!(signature.1, b"tunnel negotiation failed");
    signature
}

pub fn action_request(action: &ActionValidity, proof: &str) -> Request<()> {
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

pub fn action_request_with_headers(headers: &HeaderMap) -> Request<()> {
    let mut request = Request::builder()
        .method("POST")
        .uri("https://endpoint.test/app")
        .body(())
        .expect("action request");
    *request.headers_mut() = headers.clone();
    request
}

pub struct Fixture {
    pub endpoint: Arc<PortalTrustProfile>,
    pub operator: Arc<PortalTrustProfile>,
    pub grant: ChannelGrant,
    pub peer: PeerPolicy,
    pub channel: PortalChannel,
    pub rendezvous: RendezvousContext,
    pub endpoint_minted: portal::mint::MintedPortal,
    pub operator_minted: portal::mint::MintedPortal,
}

pub fn fixture(width: u8) -> Fixture {
    fixture_with_name(width, "endpoint.test", "127.0.0.1:4545")
}

pub fn fixture_with_name(width: u8, endpoint_name: &str, address: &str) -> Fixture {
    let root = portal::mint::mint_root().expect("root");
    let endpoint_minted = portal::mint::mint_portal(&root).expect("endpoint");
    let operator_minted = portal::mint::mint_portal(&root).expect("operator");
    let grant = ChannelGrant::new(
        "audit",
        "portal.test",
        [0x11; 32],
        width,
        operator_minted.identity_certificate_digest(),
        endpoint_minted.identity_certificate_digest(),
    )
    .expect("grant");
    let selector = grant.selector_for_policy();
    let peer = PeerPolicy::new(
        endpoint_name,
        endpoint_minted.identity_certificate_digest(),
        endpoint_minted.discovery_encryption_public_key(),
        endpoint_minted.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("peer policy");
    let endpoint_operator = OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("endpoint operator policy");
    let operator_operator = OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        vec![selector],
    )
    .expect("operator policy");
    let endpoint = endpoint_minted
        .profile_builder(endpoint_name)
        .expect("endpoint builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(endpoint_operator)
        .channel_grant(grant.clone())
        .build()
        .expect("endpoint profile");
    let operator = operator_minted
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_operator)
        .channel_grant(grant.clone())
        .build()
        .expect("operator profile");
    Fixture {
        endpoint,
        operator,
        grant: grant.clone(),
        peer,
        channel: PortalChannel::from_grant(&grant),
        rendezvous: RendezvousContext::new_with_nonce(address, endpoint_name, [0x44; 32])
            .expect("rendezvous"),
        endpoint_minted,
        operator_minted,
    }
}

pub fn maximum_server_name() -> String {
    format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    )
}

pub fn framing_fixture() -> (Fixture, ChannelGrant) {
    let root = portal::mint::mint_root().expect("root");
    let endpoint_minted = portal::mint::mint_portal(&root).expect("endpoint");
    let operator_minted = portal::mint::mint_portal(&root).expect("operator");
    let first_grant = ChannelGrant::new(
        "b\0c",
        "a",
        [0x22; 32],
        1,
        operator_minted.identity_certificate_digest(),
        endpoint_minted.identity_certificate_digest(),
    )
    .expect("first grant");
    let second_grant = ChannelGrant::new(
        "c",
        "a\0b",
        [0x22; 32],
        1,
        operator_minted.identity_certificate_digest(),
        endpoint_minted.identity_certificate_digest(),
    )
    .expect("second grant");
    let selectors = vec![
        first_grant.selector_for_policy(),
        second_grant.selector_for_policy(),
    ];
    let peer = PeerPolicy::new(
        "endpoint.test",
        endpoint_minted.identity_certificate_digest(),
        endpoint_minted.discovery_encryption_public_key(),
        endpoint_minted.discovery_verification_public_key(),
        selectors.clone(),
    )
    .expect("peer policy");
    let endpoint_operator = OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        selectors.clone(),
    )
    .expect("endpoint operator policy");
    let operator_operator = OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        selectors,
    )
    .expect("operator policy");
    let endpoint = endpoint_minted
        .profile_builder("endpoint.test")
        .expect("endpoint builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(endpoint_operator)
        .channel_grant(first_grant.clone())
        .channel_grant(second_grant.clone())
        .build()
        .expect("endpoint profile");
    let operator = operator_minted
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_operator)
        .channel_grant(first_grant.clone())
        .channel_grant(second_grant.clone())
        .build()
        .expect("operator profile");
    (
        Fixture {
            endpoint,
            operator,
            grant: first_grant,
            peer,
            channel: PortalChannel::new("framing", "framing", [0x33; 32], 1).expect("channel"),
            rendezvous: RendezvousContext::new_with_nonce(
                "127.0.0.1:4545",
                "endpoint.test",
                [0x55; 32],
            )
            .expect("rendezvous"),
            endpoint_minted,
            operator_minted,
        },
        second_grant,
    )
}

pub fn endpoint_packet(
    fixture: &Fixture,
    endpoint: usize,
    generation: u64,
    round: u64,
) -> DropspotPacket {
    PortalChannelCodec::for_endpoint(fixture.endpoint.clone(), fixture.grant.clone())
        .expect("endpoint codec")
        .seal(
            DropspotEndpoint::from_index(endpoint).expect("endpoint index"),
            generation,
            round,
            &fixture.rendezvous,
        )
        .expect("seal")
}

pub fn operator_codec(fixture: &Fixture) -> PortalChannelCodec {
    PortalChannelCodec::for_operator(
        fixture.operator.clone(),
        fixture.grant.clone(),
        fixture.peer.clone(),
    )
    .expect("operator codec")
}

pub fn alternate_profile(
    fixture: &Fixture,
    local_name: &str,
    discovery_private_key: Option<[u8; 32]>,
    discovery_signing_key: Option<[u8; 32]>,
) -> Arc<PortalTrustProfile> {
    let selector = fixture.grant.selector_for_policy();
    let endpoint_operator = OperatorPolicy::new(
        fixture.operator_minted.identity_certificate_digest(),
        "operator.test",
        fixture.operator_minted.discovery_encryption_public_key(),
        fixture.operator_minted.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("operator policy");
    let peer = PeerPolicy::new(
        "endpoint.test",
        fixture.endpoint_minted.identity_certificate_digest(),
        fixture.endpoint_minted.discovery_encryption_public_key(),
        fixture.endpoint_minted.discovery_verification_public_key(),
        vec![selector],
    )
    .expect("peer policy");
    let mut builder = if local_name == "endpoint.test" {
        fixture
            .endpoint_minted
            .profile_builder(local_name)
            .expect("endpoint builder")
    } else {
        fixture
            .operator_minted
            .profile_builder(local_name)
            .expect("operator builder")
    }
    .clock(Arc::new(SystemClock))
    .peer_policy(peer)
    .operator_policy(endpoint_operator)
    .channel_grant(fixture.grant.clone());
    if let Some(key) = discovery_private_key {
        builder = builder
            .discovery_private_key(key)
            .expected_discovery_encryption_key(
                portal::DiscoveryDecryptionKey::from_bytes(key).public_key(),
            );
    }
    if let Some(key) = discovery_signing_key {
        builder = builder
            .discovery_signing_key(key)
            .expected_discovery_verification_key(
                portal::DiscoverySigningKey::from_bytes(key)
                    .verifying_key()
                    .to_bytes(),
            );
    }
    builder.build().expect("alternate profile")
}

pub fn public_surface_fixture() -> (
    PortalChannel,
    Arc<PortalTrustProfile>,
    Arc<PortalTrustProfile>,
    ChannelGrant,
    PeerPolicy,
) {
    let root = portal::mint::mint_root().unwrap();
    let endpoint = portal::mint::mint_portal(&root).unwrap();
    let operator = portal::mint::mint_portal(&root).unwrap();
    let grant = ChannelGrant::new(
        "target-a",
        "portal.wake.v2",
        [0x11; 32],
        1,
        operator.identity_certificate_digest(),
        endpoint.identity_certificate_digest(),
    )
    .unwrap();
    let selector = grant.selector_for_policy();
    let peer = PeerPolicy::new(
        "endpoint.test",
        endpoint.identity_certificate_digest(),
        endpoint.discovery_encryption_public_key(),
        endpoint.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .unwrap();
    let operator_policy = OperatorPolicy::new(
        operator.identity_certificate_digest(),
        "operator.test",
        operator.discovery_encryption_public_key(),
        operator.discovery_verification_public_key(),
        vec![selector],
    )
    .unwrap();
    let endpoint_profile = endpoint
        .profile_builder("endpoint.test")
        .unwrap()
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_policy.clone())
        .channel_grant(grant.clone())
        .build()
        .unwrap();
    let operator_profile = operator
        .profile_builder("operator.test")
        .unwrap()
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_policy)
        .channel_grant(grant.clone())
        .build()
        .unwrap();
    (
        PortalChannel::from_grant(&grant),
        endpoint_profile,
        operator_profile,
        grant,
        peer,
    )
}

pub fn public_tunnel_profile() -> (Arc<PortalTrustProfile>, portal::GrantSelector) {
    let root = portal::mint::mint_root().unwrap();
    let minted = portal::mint::mint_portal(&root).unwrap();
    let operator_digest = [0x22; 32];
    let operator_decryption = portal::DiscoveryDecryptionKey::from_bytes([0x24; 32]);
    let operator_signing = portal::DiscoverySigningKey::from_bytes([0x25; 32]);
    let peer_decryption = portal::DiscoveryDecryptionKey::from_bytes([0x26; 32]);
    let peer_signing = portal::DiscoverySigningKey::from_bytes([0x27; 32]);
    let grant = ChannelGrant::new(
        "target-a",
        "portal.wake.v1",
        [0x11; 32],
        3,
        operator_digest,
        minted.identity_certificate_digest(),
    )
    .unwrap();
    let selector = grant.selector_for_policy();
    let peer = PeerPolicy::new(
        "localhost",
        minted.identity_certificate_digest(),
        peer_decryption.public_key(),
        peer_signing.verifying_key().to_bytes(),
        vec![selector.clone()],
    )
    .unwrap();
    let operator = OperatorPolicy::new(
        operator_digest,
        "operator.test",
        operator_decryption.public_key(),
        operator_signing.verifying_key().to_bytes(),
        vec![selector.clone()],
    )
    .unwrap();
    let profile = minted
        .profile_builder("local.test")
        .unwrap()
        .clock(Arc::new(SystemClock))
        .peer_policy(peer)
        .operator_policy(operator)
        .channel_grant(grant)
        .build()
        .unwrap();
    (profile, selector)
}
