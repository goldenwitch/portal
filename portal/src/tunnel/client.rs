use std::{net::SocketAddr, sync::Arc, time::Duration};

use h3::error::ConnectionError;
use h3_quinn::{
    quinn::{self, crypto::rustls::QuicClientConfig},
    Connection as H3Connection, OpenStreams,
};
use http::{Request, StatusCode};
use tokio::task::JoinHandle;

use crate::{
    trust::{
        stage1_fields, stage2_fields, stage3_fields, stage4_fields, ChannelGrant,
        PortalTrustProfile,
    },
    ActionValidity, PortalChannel, RendezvousContext, WakeTimeAgreement,
};

use super::{
    binding::{bootstrap_for, TunnelBinding},
    credentials::{issue_leaf, CredentialRole, IssuedCredential},
    headers::{
        header_i64, header_text, hex_encode, require_exact_headers, ACTION_EXPIRES_HEADER,
        ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
        BOOTSTRAP_DIGEST_HEADER, DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS,
        DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS, SESSION_NONCE_HEADER, SESSION_PROOF_HEADER,
        STAGE_FOUR_HEADERS, STAGE_TWO_HEADERS, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
        TIME_ENDPOINT_SENT_HEADER, TIME_OPERATOR_RECEIVED_HEADER, TIME_OPERATOR_SENT_HEADER,
        TIME_PATH,
    },
    listener::portal_provider,
    verify::{extract_peer_chain, verify_server_chain},
    ClientRequestStream, DriverGuard, TunnelError, TunnelFailure,
};

const ALPN: &[u8] = b"h3";

pub fn client_config(
    rendezvous: &RendezvousContext,
    profile: Arc<PortalTrustProfile>,
    grant: &ChannelGrant,
) -> Result<quinn::ClientConfig, TunnelError> {
    let bootstrap = bootstrap_for(rendezvous)?;
    let peer = profile
        .peer_policy(bootstrap.server_name().as_str())
        .map_err(|_| TunnelFailure::PeerNotAuthorized)?;
    if peer.endpoint_identity_digest() != grant.endpoint_identity_digest()
        || profile.identity_certificate_digest() != grant.operator_identity_digest()
    {
        return Err(TunnelFailure::PeerNotAuthorized.into());
    }
    let operator = profile
        .operator_policy(grant.operator_identity_digest())
        .map_err(|_| TunnelFailure::PeerNotAuthorized)?;
    let credential = issue_leaf(
        &profile,
        CredentialRole::Operator,
        operator.canonical_name(),
    )?;
    let expected_digest = *peer.endpoint_identity_digest();
    client_tls_config(
        profile,
        bootstrap.server_name().as_str(),
        expected_digest,
        credential,
    )
}

pub struct PortalClientSession {
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    send_request: h3::client::SendRequest<OpenStreams, bytes::Bytes>,
    driver: JoinHandle<Result<(), ConnectionError>>,
    agreement: WakeTimeAgreement,
    channel: PortalChannel,
    session_nonce: Vec<u8>,
    binding: TunnelBinding,
}

impl PortalClientSession {
    pub async fn connect(
        rendezvous: &RendezvousContext,
        channel: PortalChannel,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
    ) -> Result<Self, TunnelError> {
        let budget = Duration::from_secs(profile.parameters().handshake_budget_seconds());
        tokio::time::timeout(
            budget,
            Self::connect_inner(rendezvous, channel, profile, grant),
        )
        .await
        .map_err(|_| TunnelFailure::HandshakeBudgetExceeded)?
    }

    async fn connect_inner(
        rendezvous: &RendezvousContext,
        channel: PortalChannel,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
    ) -> Result<Self, TunnelError> {
        let bootstrap = bootstrap_for(rendezvous)?;
        let peer_policy = profile
            .peer_policy(bootstrap.server_name().as_str())
            .map_err(|_| TunnelFailure::PeerNotAuthorized)?;
        if peer_policy.endpoint_identity_digest() != grant.endpoint_identity_digest()
            || profile.identity_certificate_digest() != grant.operator_identity_digest()
        {
            return Err(TunnelFailure::PeerNotAuthorized.into());
        }
        let operator = profile
            .operator_policy(grant.operator_identity_digest())
            .map_err(|_| TunnelFailure::PeerNotAuthorized)?;
        if !operator
            .permitted_grants()
            .contains(&grant.selector_for_policy())
        {
            return Err(TunnelFailure::PeerNotAuthorized.into());
        }
        let credential = issue_leaf(
            &profile,
            CredentialRole::Operator,
            operator.canonical_name(),
        )?;
        let local_bind = if bootstrap.address().is_ipv4() {
            SocketAddr::from(([0, 0, 0, 0], 0))
        } else {
            SocketAddr::from(([0; 8], 0))
        };
        super::install_crypto_provider();
        let endpoint = quinn::Endpoint::client(local_bind)?;
        let config = client_tls_config(
            profile.clone(),
            bootstrap.server_name().as_str(),
            *peer_policy.endpoint_identity_digest(),
            credential,
        )?;
        let connection = endpoint
            .connect_with(
                config,
                bootstrap.address(),
                bootstrap.server_name().as_str(),
            )?
            .await?;
        let peer_chain = extract_peer_chain(&connection)?;
        let peer = verify_server_chain(
            &profile,
            &peer_chain,
            bootstrap.server_name().as_str(),
            grant.endpoint_identity_digest(),
        )?;
        let binding = TunnelBinding::new(
            profile.clone(),
            &channel,
            grant,
            &bootstrap,
            &connection,
            peer,
        )?;
        let h3_connection = H3Connection::new(connection.clone());
        let (mut driver, mut send_request) = h3::client::new(h3_connection).await?;
        let mut driver = DriverGuard(Some(tokio::spawn(async move {
            Err::<(), ConnectionError>(
                std::future::poll_fn(|context| driver.poll_close(context)).await,
            )
        })));
        let operator_sent = trusted_millis(&profile)?;
        let request = Request::builder()
            .method("POST")
            .uri(format!("https://{}{TIME_PATH}", bootstrap.server_name()))
            .header(SESSION_NONCE_HEADER, hex_encode(bootstrap.session_nonce()))
            .header(BOOTSTRAP_DIGEST_HEADER, hex_encode(&bootstrap.sha256()?))
            .header(
                SESSION_PROOF_HEADER,
                binding.proof_hex(1, &stage1_fields(operator_sent))?,
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .body(())?;
        let mut stream = send_request.send_request(request).await?;
        stream.finish().await?;
        let response = stream.recv_response().await?;
        if response.status() != StatusCode::OK {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        require_exact_headers(response.headers(), STAGE_TWO_HEADERS)?;
        let endpoint_received = header_i64(response.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
        let endpoint_sent = header_i64(response.headers(), TIME_ENDPOINT_SENT_HEADER)?;
        let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
        let body = super::collect_client_body(&mut stream).await?;
        if !body.is_empty() {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        binding.verify_hex(
            2,
            &stage2_fields(operator_sent, endpoint_received, endpoint_sent),
            &endpoint_proof,
        )?;
        let operator_received = trusted_millis(&profile)?;
        let agreement = WakeTimeAgreement::negotiate(
            bootstrap.session_nonce(),
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS,
            DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS,
        )?;
        let request = Request::builder()
            .method("POST")
            .uri(format!(
                "https://{}{TIME_CONFIRM_PATH}",
                bootstrap.server_name()
            ))
            .header(
                SESSION_PROOF_HEADER,
                binding.proof_hex(
                    3,
                    &stage3_fields(
                        operator_sent,
                        endpoint_received,
                        endpoint_sent,
                        operator_received,
                    ),
                )?,
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
            .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
            .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
            .body(())?;
        let mut stream = send_request.send_request(request).await?;
        stream.finish().await?;
        let response = stream.recv_response().await?;
        if response.status() != StatusCode::OK {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        require_exact_headers(response.headers(), STAGE_FOUR_HEADERS)?;
        let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
        let body = super::collect_client_body(&mut stream).await?;
        if !body.is_empty() {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        binding.verify_hex(
            4,
            &stage4_fields(
                operator_sent,
                endpoint_received,
                endpoint_sent,
                operator_received,
            ),
            &endpoint_proof,
        )?;
        let driver = driver.0.take().ok_or(TunnelFailure::InvalidNegotiation)?;
        Ok(Self {
            endpoint,
            connection,
            send_request,
            driver,
            agreement,
            channel,
            session_nonce: bootstrap.session_nonce().to_vec(),
            binding,
        })
    }

    pub fn agreement(&self) -> &WakeTimeAgreement {
        &self.agreement
    }

    pub fn channel(&self) -> &PortalChannel {
        &self.channel
    }

    pub fn session_nonce(&self) -> &[u8] {
        &self.session_nonce
    }

    pub fn peer_identity_digest(&self) -> &[u8; 32] {
        &self.binding.peer().identity_digest
    }

    pub fn peer_leaf_public_key(&self) -> &[u8] {
        &self.binding.peer().leaf_public_key
    }

    pub fn peer_certificate_chain(&self) -> &[rustls::pki_types::CertificateDer<'static>] {
        &self.binding.peer().chain
    }

    pub fn action_proof_hex(&self, action: &ActionValidity) -> Result<String, TunnelError> {
        self.binding.ensure_live()?;
        let fields = crate::trust::stage5_fields(
            action.action_id(),
            action.sequence(),
            action.not_before_millis(),
            action.expires_at_millis(),
        )?;
        self.binding.proof_hex(5, &fields)
    }

    pub async fn send_request(
        &mut self,
        request: Request<()>,
    ) -> Result<ClientRequestStream, TunnelError> {
        self.binding.ensure_live()?;
        Ok(self.send_request.send_request(request).await?)
    }

    pub async fn finish(self) -> Result<(), TunnelError> {
        self.connection
            .close(quinn::VarInt::from_u32(0), b"Portal session complete");
        self.driver.abort();
        let _ = self.driver.await;
        self.endpoint.wait_idle().await;
        Ok(())
    }
}

fn client_tls_config(
    profile: Arc<PortalTrustProfile>,
    server_name: &str,
    expected_digest: [u8; 32],
    credential: IssuedCredential,
) -> Result<quinn::ClientConfig, TunnelError> {
    let provider = portal_provider();
    let mut tls_config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(super::verify::PortalServerVerifier::new(
            profile,
            server_name.to_owned(),
            expected_digest,
        )))
        .with_client_auth_cert(credential.chain, credential.key)?;
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    tls_config.enable_early_data = false;
    tls_config.resumption = rustls::client::Resumption::disabled();
    Ok(quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(tls_config)?,
    )))
}

fn trusted_millis(profile: &PortalTrustProfile) -> Result<i64, TunnelError> {
    profile
        .trusted_time()
        .map_err(|_| TunnelFailure::ClockUnavailable)?
        .checked_mul(1_000)
        .ok_or(TunnelFailure::ClockUnavailable.into())
}

#[allow(dead_code)]
fn _action_header_names() -> [&'static str; 4] {
    [
        ACTION_ID_HEADER,
        ACTION_SEQUENCE_HEADER,
        ACTION_NOT_BEFORE_HEADER,
        ACTION_EXPIRES_HEADER,
    ]
}
