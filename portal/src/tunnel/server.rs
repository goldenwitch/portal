use std::time::Duration;

use bytes::Bytes;
use h3_quinn::{quinn, Connection as H3Connection};
use http::{Request, Response, StatusCode};

use crate::{
    trust::{stage1_fields, stage2_fields, stage3_fields, stage4_fields, stage5_fields},
    ActionValidity, ClockRole, PortalChannel, PublicationRegistry, TimeAgreementError,
    WakeTimeAgreement,
};

use super::{
    binding::{bootstrap_for, TunnelBinding},
    finish_server_stream,
    headers::{
        header_hex32, header_i64, header_text, header_u64, require_empty_body,
        require_exact_headers, require_request_shape, ACTION_EXPIRES_HEADER, ACTION_HEADERS,
        ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
        BOOTSTRAP_DIGEST_HEADER, DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS, SESSION_NONCE_HEADER,
        SESSION_PROOF_HEADER, STAGE_ONE_HEADERS, STAGE_THREE_HEADERS, TIME_CONFIRM_PATH,
        TIME_ENDPOINT_RECEIVED_HEADER, TIME_ENDPOINT_SENT_HEADER, TIME_LIFETIME_HEADER,
        TIME_OPERATOR_RECEIVED_HEADER, TIME_OPERATOR_SENT_HEADER, TIME_PATH,
    },
    listener::IncomingPortalConnection,
    ServerRequestStream, TunnelError, TunnelFailure,
};

// authentication.md §Opening exchange uses one generic wire failure for every negotiation error.
const NEGOTIATION_CLOSE_CODE: u32 = 0x100;
const NEGOTIATION_CLOSE_REASON: &[u8] = b"tunnel negotiation failed";

fn close_negotiation(connection: &quinn::Connection) {
    connection.close(
        quinn::VarInt::from_u32(NEGOTIATION_CLOSE_CODE),
        NEGOTIATION_CLOSE_REASON,
    );
}

struct NegotiationCloseGuard {
    connection: quinn::Connection,
    armed: bool,
}

impl NegotiationCloseGuard {
    fn new(connection: quinn::Connection) -> Self {
        Self {
            connection,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for NegotiationCloseGuard {
    fn drop(&mut self) {
        if self.armed {
            close_negotiation(&self.connection);
        }
    }
}

pub struct PortalServerSession {
    connection: h3::server::Connection<H3Connection, Bytes>,
    transport: quinn::Connection,
    channel: PortalChannel,
    session_nonce: Vec<u8>,
    agreement: WakeTimeAgreement,
    binding: TunnelBinding,
    server_name: String,
}

pub struct PortalServerRequest {
    pub request: Request<()>,
    pub stream: ServerRequestStream,
    pub action: ActionValidity,
}

impl PortalServerSession {
    pub async fn accept(
        incoming: IncomingPortalConnection,
        channel: PortalChannel,
        publications: PublicationRegistry,
    ) -> Result<Self, TunnelError> {
        let profile = incoming.profile.clone();
        let budget = Duration::from_secs(profile.parameters().handshake_budget_seconds());
        let transport = incoming.connection.clone();
        match tokio::time::timeout(budget, Self::accept_inner(incoming, channel, publications))
            .await
        {
            Ok(Ok(session)) => Ok(session),
            Ok(Err(error)) => {
                close_negotiation(&transport);
                Err(error)
            }
            Err(_) => {
                close_negotiation(&transport);
                Err(TunnelFailure::HandshakeBudgetExceeded.into())
            }
        }
    }

    async fn accept_inner(
        incoming: IncomingPortalConnection,
        channel: PortalChannel,
        publications: PublicationRegistry,
    ) -> Result<Self, TunnelError> {
        let profile = incoming.profile.clone();
        let incoming_server_name = incoming.server_name().to_owned();
        let incoming_peer_identity = *incoming.peer_identity_digest();
        let incoming_peer = incoming.peer.clone();
        let raw_connection = incoming.connection.clone();
        let connection = incoming.connection;
        let _pending_verification_permit = incoming.pending_verification_permit;
        let mut connection = h3::server::Connection::new(H3Connection::new(connection)).await?;
        let mut close_guard = NegotiationCloseGuard::new(raw_connection.clone());
        let Some(resolver) = connection.accept().await? else {
            return Err(TunnelFailure::InvalidNegotiation.into());
        };
        let (request, mut stream) = resolver.resolve_request().await?;
        require_request_shape(&request, TIME_PATH, &incoming_server_name)?;
        require_exact_headers(request.headers(), STAGE_ONE_HEADERS)?;
        require_empty_body(&mut stream).await?;
        let session_nonce = header_hex32(request.headers(), SESSION_NONCE_HEADER)?;
        // authentication.md §Opening exchange selects the active publication by nonce before proof verification.
        let publication = publications
            .lookup(&session_nonce, &incoming_peer_identity)
            .map_err(|error| -> TunnelError { Box::new(error) })?;
        let bootstrap = bootstrap_for(publication.rendezvous())?;
        let grant = publication.grant().clone();
        if incoming_server_name != bootstrap.server_name().as_str()
            || profile.identity_certificate_digest() != grant.endpoint_identity_digest()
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
        let binding = TunnelBinding::new(
            profile.clone(),
            &channel,
            grant.clone(),
            &bootstrap,
            &raw_connection,
            incoming_peer,
        )?;
        let bootstrap_digest = header_hex32(request.headers(), BOOTSTRAP_DIGEST_HEADER)?;
        if bootstrap_digest != bootstrap.sha256()? {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        let operator_sent = header_i64(request.headers(), TIME_OPERATOR_SENT_HEADER)?;
        let operator_proof = header_text(request.headers(), SESSION_PROOF_HEADER)?;
        binding.verify_hex(1, &stage1_fields(operator_sent), &operator_proof)?;
        let endpoint_received = super::trusted_millis(&profile)?;
        let endpoint_sent = super::trusted_millis(&profile)?;
        let lifetime_offer = binding.remaining_lifetime_millis()?;
        let response = Response::builder()
            .status(StatusCode::OK)
            .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
            .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
            .header(TIME_LIFETIME_HEADER, lifetime_offer.to_string())
            .header(
                SESSION_PROOF_HEADER,
                binding.proof_hex(
                    2,
                    &stage2_fields(
                        operator_sent,
                        endpoint_received,
                        endpoint_sent,
                        lifetime_offer,
                    ),
                )?,
            )
            .body(())?;
        stream.send_response(response).await?;
        finish_server_stream(&mut stream).await?;

        let Some(resolver) = connection.accept().await? else {
            return Err(TunnelFailure::InvalidNegotiation.into());
        };
        let (request, mut stream) = resolver.resolve_request().await?;
        // Reject speculative application streams while the confirmation gate is closed.
        require_request_shape(
            &request,
            TIME_CONFIRM_PATH,
            bootstrap.server_name().as_str(),
        )?;
        require_exact_headers(request.headers(), STAGE_THREE_HEADERS)?;
        require_empty_body(&mut stream).await?;
        // authentication.md §Publication and replay lifetime requires an active-publication recheck before confirmation.
        let refreshed_publication = publications
            .lookup(&session_nonce, &incoming_peer_identity)
            .map_err(|error| -> TunnelError { Box::new(error) })?;
        if refreshed_publication.rendezvous() != publication.rendezvous()
            || refreshed_publication.grant() != publication.grant()
        {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        let provided_operator_sent = header_i64(request.headers(), TIME_OPERATOR_SENT_HEADER)?;
        let provided_endpoint_received =
            header_i64(request.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
        let provided_endpoint_sent = header_i64(request.headers(), TIME_ENDPOINT_SENT_HEADER)?;
        let operator_received = header_i64(request.headers(), TIME_OPERATOR_RECEIVED_HEADER)?;
        let chosen_lifetime = header_i64(request.headers(), TIME_LIFETIME_HEADER)?;
        if provided_operator_sent != operator_sent
            || provided_endpoint_received != endpoint_received
            || provided_endpoint_sent != endpoint_sent
            || chosen_lifetime <= 0
            || chosen_lifetime > lifetime_offer
        {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
        let operator_proof = header_text(request.headers(), SESSION_PROOF_HEADER)?;
        binding.verify_hex(
            3,
            &stage3_fields(
                operator_sent,
                endpoint_received,
                endpoint_sent,
                operator_received,
                chosen_lifetime,
            ),
            &operator_proof,
        )?;
        let agreement = WakeTimeAgreement::negotiate(
            bootstrap.session_nonce(),
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS,
            chosen_lifetime as u64,
        )?;
        let response = Response::builder()
            .status(StatusCode::OK)
            .header(TIME_LIFETIME_HEADER, chosen_lifetime.to_string())
            .header(
                SESSION_PROOF_HEADER,
                binding.proof_hex(
                    4,
                    &stage4_fields(
                        operator_sent,
                        endpoint_received,
                        endpoint_sent,
                        operator_received,
                        chosen_lifetime,
                    ),
                )?,
            )
            .body(())?;
        stream.send_response(response).await?;
        finish_server_stream(&mut stream).await?;
        binding.commit_ready(&publications, &publication)?;
        close_guard.disarm();
        Ok(Self {
            connection,
            transport: raw_connection,
            channel,
            session_nonce: bootstrap.session_nonce().to_vec(),
            agreement,
            binding,
            server_name: bootstrap.server_name().as_str().to_owned(),
        })
    }

    pub fn agreement(&self) -> &WakeTimeAgreement {
        &self.agreement
    }

    pub fn session_nonce(&self) -> &[u8] {
        &self.session_nonce
    }

    pub fn channel(&self) -> &PortalChannel {
        &self.channel
    }

    pub fn peer_identity_digest(&self) -> &[u8; 32] {
        &self.binding.peer().identity_certificate_digest
    }

    pub fn peer_leaf_public_key(&self) -> &[u8] {
        &self.binding.peer().leaf_public_key
    }

    pub async fn next_request(&mut self) -> Result<Option<PortalServerRequest>, TunnelError> {
        // authentication.md §Lifecycle policy rechecks credentials and deadlines before action release.
        if let Err(error) = self.binding.ensure_live() {
            close_negotiation(&self.transport);
            return Err(error);
        }
        let resolver = match self.connection.accept().await {
            Ok(Some(resolver)) => resolver,
            Ok(None) => return Ok(None),
            Err(error) if error.is_h3_no_error() => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let (request, stream) = resolver.resolve_request().await?;
        if request.method() != http::Method::POST
            || request.uri().query().is_some()
            || request.uri().authority().map(|value| value.as_str())
                != Some(self.server_name.as_str())
            || request.uri().path() == TIME_PATH
            || request.uri().path() == TIME_CONFIRM_PATH
        {
            return Err(TunnelFailure::UnexpectedRequest.into());
        }
        require_exact_headers(request.headers(), ACTION_HEADERS)?;
        let action = ActionValidity::new(
            header_text(request.headers(), ACTION_ID_HEADER)?,
            header_u64(request.headers(), ACTION_SEQUENCE_HEADER)?,
            &self.session_nonce,
            header_i64(request.headers(), ACTION_NOT_BEFORE_HEADER)?,
            header_i64(request.headers(), ACTION_EXPIRES_HEADER)?,
        )?;
        let fields = stage5_fields(
            action.action_id(),
            action.sequence(),
            action.not_before_millis(),
            action.expires_at_millis(),
        )?;
        binding_verify_action(
            &self.binding,
            &fields,
            &header_text(request.headers(), SESSION_PROOF_HEADER)?,
        )?;
        let now = match super::trusted_millis(self.binding.profile()) {
            Ok(now) => now,
            Err(error) => {
                close_negotiation(&self.transport);
                return Err(error);
            }
        };
        self.agreement
            .accepts_action(&action, ClockRole::Endpoint, now)
            .map_err(|error| format_action_error(error, &self.agreement, now))?;
        if let Err(error) = self.binding.ensure_live() {
            close_negotiation(&self.transport);
            return Err(error);
        }
        Ok(Some(PortalServerRequest {
            request,
            stream,
            action,
        }))
    }

    pub async fn finish(self) -> Result<(), TunnelError> {
        self.transport
            .close(quinn::VarInt::from_u32(0), b"session complete");
        let _ = self.transport.closed().await;
        Ok(())
    }
}

fn binding_verify_action(
    binding: &TunnelBinding,
    fields: &[u8],
    supplied: &str,
) -> Result<(), TunnelError> {
    binding.verify_hex(5, fields, supplied)
}

fn format_action_error(
    error: TimeAgreementError,
    agreement: &WakeTimeAgreement,
    now: i64,
) -> TunnelError {
    match agreement.shared_window(ClockRole::Endpoint, now) {
        Ok(window) => format!(
            "action rejected: {error}; now={now} shared={}..{} offset={} uncertainty={} valid_until={}",
            window.earliest_millis(),
            window.latest_millis(),
            agreement.endpoint_offset_millis(),
            agreement.uncertainty_millis(),
            agreement.valid_until_shared_millis()
        )
        .into(),
        Err(window_error) => format!("action rejected: {error}; window error: {window_error}").into(),
    }
}
