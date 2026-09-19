#![forbid(unsafe_code)]

mod board;
mod discovery;
mod quorum;
mod session;
mod transport;
pub mod trust;
mod tunnel;

pub use board::{
    Board, BoardEndpoint, BoardEndpointService, BoardEndpointSnapshot, BoardError, BoardPacket,
    BoardProfile, BoardSlotRecord, InMemoryBoard, SlotSelector, SystemSlotSelector,
    BOARD_ENDPOINT_COUNT, BOARD_PACKET_BYTES, BOARD_SLOT_COUNT, MAX_QUORUM_WIDTH,
};
pub use discovery::{
    AuthenticatedDiscovery, DiscoveryError, PortalChannelCodec, Publication, PublicationRegistry,
    DISCOVERY_PACKET_BYTES, MAX_BOOTSTRAP_BYTES as MAX_DISCOVERY_BOOTSTRAP_BYTES,
    MAX_MESSAGE_BYTES as MAX_DISCOVERY_MESSAGE_BYTES, PDP_MAGIC,
};
pub use quorum::{
    select_contiguous_block, ContiguousBlock, QuorumAccumulator, QuorumObservation,
    RoundAssignment, RoundCandidate,
};
pub use session::{
    PeerDiscovery, PortalSession, PortalSessionError, PortalSessionRole, PortalSessionState,
};

pub use transport::{
    decode_snapshot, encode_snapshot, observed_network_restrictions, probe_board_reads,
    probe_board_roundtrip, BoardAddressAttempt, BoardAddressFamily, BoardAddressOutcome,
    BoardConfig, BoardConfigError, BoardDiscoveryError, BoardNetworkRestriction, BoardNodeIdentity,
    BoardReadObservation, BoardReadState, BoardRendezvousProvider, BoardRoundtripObservation,
    BoardServerTarget, NoTelemetry, PortalTelemetry,
};
pub use trust::*;
pub use tunnel::{
    client_config, collect_client_body, collect_server_body, finish_server_stream,
    ClientRequestStream, IncomingPortalConnection, PortalClientSession, PortalListener,
    PortalServerRequest, PortalServerSession, ServerRequestStream, TunnelError, TunnelFailure,
    ACTION_EXPIRES_HEADER, ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
    BOOTSTRAP_DIGEST_HEADER, DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS, SESSION_NONCE_HEADER,
    SESSION_PROOF_HEADER, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER, TIME_LIFETIME_HEADER, TIME_OPERATOR_RECEIVED_HEADER,
    TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};

use std::net::SocketAddr;

use trust::{
    RendezvousBootstrap as TrustRendezvousBootstrap,
    RendezvousBootstrapError as TrustRendezvousBootstrapError,
    RENDEZVOUS_MAGIC as TRUST_RENDEZVOUS_MAGIC,
};

#[derive(Clone, PartialEq, Eq)]
pub struct RendezvousContext {
    bootstrap: TrustRendezvousBootstrap,
}

impl std::fmt::Debug for RendezvousContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RendezvousContext(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendezvousError {
    InvalidAddress,
    InvalidBootstrap,
    EntropyUnavailable,
}

impl std::fmt::Display for RendezvousError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidAddress => "rendezvous address is invalid",
            Self::InvalidBootstrap => "rendezvous bootstrap is invalid",
            Self::EntropyUnavailable => "rendezvous session entropy is unavailable",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for RendezvousError {}

impl From<TrustRendezvousBootstrapError> for RendezvousError {
    fn from(_: TrustRendezvousBootstrapError) -> Self {
        Self::InvalidBootstrap
    }
}

impl RendezvousContext {
    pub fn new(
        address: impl ToString,
        server_name: impl Into<String>,
    ) -> Result<Self, RendezvousError> {
        let mut session_nonce = [0u8; 32];
        getrandom::fill(&mut session_nonce).map_err(|_| RendezvousError::EntropyUnavailable)?;
        Self::new_with_nonce(address, server_name, session_nonce)
    }

    pub fn new_with_nonce(
        address: impl ToString,
        server_name: impl Into<String>,
        session_nonce: impl AsRef<[u8]>,
    ) -> Result<Self, RendezvousError> {
        let address = address
            .to_string()
            .parse::<SocketAddr>()
            .map_err(|_| RendezvousError::InvalidAddress)?;
        let bootstrap = TrustRendezvousBootstrap::new(address, server_name.into(), session_nonce)?;
        Ok(Self { bootstrap })
    }

    pub fn address(&self) -> SocketAddr {
        self.bootstrap.address()
    }

    pub fn server_name(&self) -> &str {
        self.bootstrap.server_name().as_str()
    }

    pub fn session_nonce(&self) -> &[u8] {
        self.bootstrap.session_nonce()
    }

    pub(crate) fn bootstrap(&self) -> &TrustRendezvousBootstrap {
        &self.bootstrap
    }

    pub fn encode_board_payload(&self) -> Vec<u8> {
        self.bootstrap
            .encode()
            .expect("validated rendezvous bootstrap encodes")
    }

    pub fn decode_board_payload(payload: &[u8]) -> Result<Self, ProtocolError> {
        if payload.len() < TRUST_RENDEZVOUS_MAGIC.len() || &payload[..4] != TRUST_RENDEZVOUS_MAGIC {
            return Err(ProtocolError::UnsupportedVersion);
        }
        let bootstrap = TrustRendezvousBootstrap::decode(payload).map_err(|error| match error {
            TrustRendezvousBootstrapError::WrongMagic => ProtocolError::UnsupportedVersion,
            TrustRendezvousBootstrapError::Encoding(_)
            | TrustRendezvousBootstrapError::Name(_)
            | TrustRendezvousBootstrapError::InvalidAddressFamily(_)
            | TrustRendezvousBootstrapError::InvalidPort
            | TrustRendezvousBootstrapError::Ipv4MappedIpv6
            | TrustRendezvousBootstrapError::NonZeroIpv6Scope
            | TrustRendezvousBootstrapError::InvalidSessionNonce { .. } => {
                ProtocolError::InvalidMessage
            }
        })?;
        Ok(Self { bootstrap })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct DiscoveredRendezvous {
    rendezvous: RendezvousContext,
    generation: u64,
    round: u64,
    peer_policy: PeerPolicy,
}

impl std::fmt::Debug for DiscoveredRendezvous {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DiscoveredRendezvous")
            .field("rendezvous", &"<redacted>")
            .field("generation", &self.generation)
            .field("round", &self.round)
            .field("peer_policy", &"<redacted>")
            .finish()
    }
}

impl DiscoveredRendezvous {
    pub(crate) fn new(
        rendezvous: RendezvousContext,
        generation: u64,
        round: u64,
        peer_policy: PeerPolicy,
    ) -> Self {
        Self {
            rendezvous,
            generation,
            round,
            peer_policy,
        }
    }

    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }

    pub fn address(&self) -> SocketAddr {
        self.rendezvous.address()
    }

    pub fn server_name(&self) -> &str {
        self.rendezvous.server_name()
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn round(&self) -> u64 {
        self.round
    }

    pub fn peer_policy(&self) -> &PeerPolicy {
        &self.peer_policy
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockRole {
    Operator,
    Endpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeWindow {
    earliest_millis: i64,
    latest_millis: i64,
}

impl TimeWindow {
    pub const fn earliest_millis(self) -> i64 {
        self.earliest_millis
    }

    pub const fn latest_millis(self) -> i64 {
        self.latest_millis
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeAgreementError {
    InvalidSessionNonce,
    InvalidExchangeOrder,
    NegativeNetworkDelay,
    Overflow,
    InvalidLifetime,
    InvalidClockUncertainty,
    InvalidActionId,
    InvalidActionWindow,
    ActionBasisMismatch,
    ActionOutsideWindow,
    ActionOutsideAgreement,
}

impl std::fmt::Display for TimeAgreementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidSessionNonce => "time agreement session nonce must be 32 bytes",
            Self::InvalidExchangeOrder => "time exchange timestamps are out of order",
            Self::NegativeNetworkDelay => "time exchange calculated a negative network delay",
            Self::Overflow => "time agreement arithmetic overflowed",
            Self::InvalidLifetime => "time agreement lifetime must be non-zero",
            Self::InvalidClockUncertainty => "clock uncertainty is too large",
            Self::InvalidActionId => {
                "action id must be 1..=255 bytes of visible ASCII, space, or tab"
            }
            Self::InvalidActionWindow => "action validity window is invalid",
            Self::ActionBasisMismatch => "action belongs to a different time basis",
            Self::ActionOutsideWindow => "action is outside its validity window",
            Self::ActionOutsideAgreement => "action extends beyond the time agreement",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TimeAgreementError {}

#[derive(Clone, PartialEq, Eq)]
pub struct WakeTimeAgreement {
    session_nonce: [u8; 32],
    operator_offset_millis: i64,
    endpoint_offset_millis: i64,
    uncertainty_millis: u64,
    established_at_shared_millis: i64,
    valid_until_shared_millis: i64,
}

impl std::fmt::Debug for WakeTimeAgreement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WakeTimeAgreement")
            .field("session_nonce", &"<redacted>")
            .field("operator_offset_millis", &self.operator_offset_millis)
            .field("endpoint_offset_millis", &self.endpoint_offset_millis)
            .field("uncertainty_millis", &self.uncertainty_millis)
            .field(
                "established_at_shared_millis",
                &self.established_at_shared_millis,
            )
            .field("valid_until_shared_millis", &self.valid_until_shared_millis)
            .finish()
    }
}

impl WakeTimeAgreement {
    pub fn negotiate(
        session_nonce: impl AsRef<[u8]>,
        operator_sent_millis: i64,
        endpoint_received_millis: i64,
        endpoint_sent_millis: i64,
        operator_received_millis: i64,
        clock_uncertainty_millis: u64,
        lifetime_millis: u64,
    ) -> Result<Self, TimeAgreementError> {
        let nonce = session_nonce.as_ref();
        if nonce.len() != 32 {
            return Err(TimeAgreementError::InvalidSessionNonce);
        }
        if lifetime_millis == 0 {
            return Err(TimeAgreementError::InvalidLifetime);
        }
        if operator_received_millis < operator_sent_millis
            || endpoint_sent_millis < endpoint_received_millis
        {
            return Err(TimeAgreementError::InvalidExchangeOrder);
        }

        let round_trip = i128::from(operator_received_millis) - i128::from(operator_sent_millis);
        let endpoint_processing =
            i128::from(endpoint_sent_millis) - i128::from(endpoint_received_millis);
        let network_delay = round_trip - endpoint_processing;
        if network_delay < 0 {
            return Err(TimeAgreementError::NegativeNetworkDelay);
        }
        // tunnel.md §Time negotiation: count odd offset numerator, odd endpoint-minus-operator halving, and odd operator midpoint; network delay already rounds up.
        let network_uncertainty = (network_delay + 1) / 2;

        // The offset is endpoint clock minus operator clock. The shared basis
        // is the midpoint, so each side applies half of that offset.
        let offset_numerator = (i128::from(endpoint_received_millis)
            - i128::from(operator_sent_millis))
            + (i128::from(endpoint_sent_millis) - i128::from(operator_received_millis));
        let endpoint_minus_operator = offset_numerator / 2;
        let operator_offset = endpoint_minus_operator.div_euclid(2);
        let endpoint_offset = -operator_offset;
        let midpoint_sum = i128::from(operator_sent_millis) + i128::from(operator_received_millis);
        let midpoint_operator = midpoint_sum / 2;
        let rounding_millis = [offset_numerator, endpoint_minus_operator, midpoint_sum]
            .into_iter()
            .filter(|value| value % 2 != 0)
            .count() as i128;
        let uncertainty =
            i128::from(clock_uncertainty_millis) + network_uncertainty + rounding_millis;
        if uncertainty > i128::from(u64::MAX) {
            return Err(TimeAgreementError::InvalidClockUncertainty);
        }
        let established = midpoint_operator + operator_offset;
        let valid_until = established + i128::from(lifetime_millis);
        if established < i128::from(i64::MIN)
            || established > i128::from(i64::MAX)
            || valid_until < i128::from(i64::MIN)
            || valid_until > i128::from(i64::MAX)
            || operator_offset < i128::from(i64::MIN)
            || operator_offset > i128::from(i64::MAX)
            || endpoint_offset < i128::from(i64::MIN)
            || endpoint_offset > i128::from(i64::MAX)
        {
            return Err(TimeAgreementError::Overflow);
        }

        let mut session_nonce_bytes = [0u8; 32];
        session_nonce_bytes.copy_from_slice(nonce);
        Ok(Self {
            session_nonce: session_nonce_bytes,
            operator_offset_millis: operator_offset as i64,
            endpoint_offset_millis: endpoint_offset as i64,
            uncertainty_millis: uncertainty as u64,
            established_at_shared_millis: established as i64,
            valid_until_shared_millis: valid_until as i64,
        })
    }

    pub fn session_nonce(&self) -> &[u8; 32] {
        &self.session_nonce
    }

    pub const fn operator_offset_millis(&self) -> i64 {
        self.operator_offset_millis
    }

    pub const fn endpoint_offset_millis(&self) -> i64 {
        self.endpoint_offset_millis
    }

    pub const fn uncertainty_millis(&self) -> u64 {
        self.uncertainty_millis
    }

    pub const fn established_at_shared_millis(&self) -> i64 {
        self.established_at_shared_millis
    }

    pub const fn valid_until_shared_millis(&self) -> i64 {
        self.valid_until_shared_millis
    }

    pub fn shared_window(
        &self,
        role: ClockRole,
        local_millis: i64,
    ) -> Result<TimeWindow, TimeAgreementError> {
        let offset = match role {
            ClockRole::Operator => self.operator_offset_millis,
            ClockRole::Endpoint => self.endpoint_offset_millis,
        };
        let shared = i128::from(local_millis) + i128::from(offset);
        let uncertainty = i128::from(self.uncertainty_millis);
        let earliest = shared - uncertainty;
        let latest = shared + uncertainty;
        if earliest < i128::from(i64::MIN)
            || earliest > i128::from(i64::MAX)
            || latest < i128::from(i64::MIN)
            || latest > i128::from(i64::MAX)
        {
            return Err(TimeAgreementError::Overflow);
        }
        Ok(TimeWindow {
            earliest_millis: earliest as i64,
            latest_millis: latest as i64,
        })
    }

    pub fn action_window(&self) -> Result<TimeWindow, TimeAgreementError> {
        let earliest =
            i128::from(self.established_at_shared_millis) - i128::from(self.uncertainty_millis);
        if earliest < i128::from(i64::MIN) || earliest > i128::from(i64::MAX) {
            return Err(TimeAgreementError::Overflow);
        }
        Ok(TimeWindow {
            earliest_millis: earliest as i64,
            latest_millis: self.valid_until_shared_millis,
        })
    }

    pub fn accepts_action(
        &self,
        action: &ActionValidity,
        role: ClockRole,
        local_millis: i64,
    ) -> Result<(), TimeAgreementError> {
        if action.session_nonce != self.session_nonce {
            return Err(TimeAgreementError::ActionBasisMismatch);
        }
        if action.expires_at_millis > self.valid_until_shared_millis {
            return Err(TimeAgreementError::ActionOutsideAgreement);
        }
        let window = self.shared_window(role, local_millis)?;
        if window.earliest_millis < action.not_before_millis
            || window.latest_millis > action.expires_at_millis
        {
            return Err(TimeAgreementError::ActionOutsideWindow);
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ActionValidity {
    action_id: String,
    sequence: u64,
    session_nonce: [u8; 32],
    not_before_millis: i64,
    expires_at_millis: i64,
}

impl std::fmt::Debug for ActionValidity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ActionValidity")
            .field("action_id", &self.action_id)
            .field("sequence", &self.sequence)
            .field("session_nonce", &"<redacted>")
            .field("not_before_millis", &self.not_before_millis)
            .field("expires_at_millis", &self.expires_at_millis)
            .finish()
    }
}

impl ActionValidity {
    pub fn new(
        action_id: impl Into<String>,
        sequence: u64,
        session_nonce: impl AsRef<[u8]>,
        not_before_millis: i64,
        expires_at_millis: i64,
    ) -> Result<Self, TimeAgreementError> {
        let action_id = action_id.into();
        let nonce = session_nonce.as_ref();
        if !trust::is_valid_action_id(&action_id) {
            return Err(TimeAgreementError::InvalidActionId);
        }
        if nonce.len() != 32 {
            return Err(TimeAgreementError::InvalidSessionNonce);
        }
        if expires_at_millis < not_before_millis {
            return Err(TimeAgreementError::InvalidActionWindow);
        }
        let mut session_nonce_bytes = [0u8; 32];
        session_nonce_bytes.copy_from_slice(nonce);
        Ok(Self {
            action_id,
            sequence,
            session_nonce: session_nonce_bytes,
            not_before_millis,
            expires_at_millis,
        })
    }

    pub fn action_id(&self) -> &str {
        &self.action_id
    }

    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    pub const fn session_nonce(&self) -> &[u8; 32] {
        &self.session_nonce
    }

    pub const fn not_before_millis(&self) -> i64 {
        self.not_before_millis
    }

    pub const fn expires_at_millis(&self) -> i64 {
        self.expires_at_millis
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    UnsupportedVersion,
    InvalidMessage,
}

pub const PORTAL_CHANNEL_KEY_LENGTH: usize = CHANNEL_SECRET_LENGTH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    EmptyId,
    EmptyDomain,
    TextTooLong { field: &'static str, actual: usize },
    InvalidKeyLength { actual: usize },
    InvalidRequiredRounds,
    EntropyUnavailable,
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyId => formatter.write_str("portal channel id is empty"),
            Self::EmptyDomain => formatter.write_str("portal channel domain is empty"),
            Self::TextTooLong { field, actual } => write!(
                formatter,
                "portal channel {field} has {actual} bytes; maximum is 255"
            ),
            Self::InvalidKeyLength { actual } => write!(
                formatter,
                "portal channel key has {actual} bytes, expected {PORTAL_CHANNEL_KEY_LENGTH}"
            ),
            Self::InvalidRequiredRounds => {
                write!(
                    formatter,
                    "portal channel requires 1..={MAX_QUORUM_WIDTH} decryption rounds"
                )
            }
            Self::EntropyUnavailable => {
                formatter.write_str("portal channel entropy is unavailable")
            }
        }
    }
}

impl std::error::Error for ChannelError {}

#[derive(Clone, PartialEq, Eq)]
pub struct PortalChannel {
    id: String,
    domain: String,
    key: [u8; PORTAL_CHANNEL_KEY_LENGTH],
    required_rounds: usize,
    generation: u64,
}

impl std::fmt::Debug for PortalChannel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PortalChannel")
            .field("id", &self.id)
            .field("domain", &self.domain)
            .field("key", &"<redacted>")
            .field("required_rounds", &self.required_rounds)
            .field("generation", &self.generation)
            .finish()
    }
}

impl PortalChannel {
    pub fn new(
        id: impl Into<String>,
        domain: impl Into<String>,
        key: impl AsRef<[u8]>,
        required_rounds: usize,
    ) -> Result<Self, ChannelError> {
        let id = id.into();
        let domain = domain.into();
        if id.is_empty() {
            return Err(ChannelError::EmptyId);
        }
        if domain.is_empty() {
            return Err(ChannelError::EmptyDomain);
        }
        if id.len() > 255 {
            return Err(ChannelError::TextTooLong {
                field: "id",
                actual: id.len(),
            });
        }
        if domain.len() > 255 {
            return Err(ChannelError::TextTooLong {
                field: "domain",
                actual: domain.len(),
            });
        }
        if !(1..=MAX_QUORUM_WIDTH).contains(&required_rounds) {
            return Err(ChannelError::InvalidRequiredRounds);
        }
        let key = key.as_ref();
        if key.len() != PORTAL_CHANNEL_KEY_LENGTH {
            return Err(ChannelError::InvalidKeyLength { actual: key.len() });
        }
        let mut key_bytes = [0u8; PORTAL_CHANNEL_KEY_LENGTH];
        key_bytes.copy_from_slice(key);
        Ok(Self {
            id,
            domain,
            key: key_bytes,
            required_rounds,
            generation: 0,
        })
    }

    pub fn from_grant(grant: &ChannelGrant) -> Self {
        Self {
            id: grant.channel_id().to_owned(),
            domain: grant.domain().to_owned(),
            key: *grant.secret_bytes(),
            required_rounds: grant.quorum_width() as usize,
            generation: 0,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    pub const fn required_rounds(&self) -> usize {
        self.required_rounds
    }

    pub(crate) const fn key_bytes(&self) -> &[u8; PORTAL_CHANNEL_KEY_LENGTH] {
        &self.key
    }

    pub fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn with_random_generation(mut self) -> Result<Self, ChannelError> {
        let mut generation = [0u8; 8];
        getrandom::fill(&mut generation).map_err(|_| ChannelError::EntropyUnavailable)?;
        self.generation = u64::from_le_bytes(generation);
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuousDecryption {
    required_rounds: usize,
    streak: usize,
    last_round: Option<u64>,
    last_generation: Option<u64>,
}

impl ContinuousDecryption {
    pub fn new(required_rounds: usize) -> Result<Self, ChannelError> {
        if required_rounds == 0 {
            return Err(ChannelError::InvalidRequiredRounds);
        }
        Ok(Self {
            required_rounds,
            streak: 0,
            last_round: None,
            last_generation: None,
        })
    }

    pub(crate) fn accept(&mut self, authenticated: bool) -> bool {
        if authenticated {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.streak = 0;
            self.last_round = None;
            self.last_generation = None;
        }
        self.complete()
    }

    pub fn accepts_generation_round(&self, generation: u64, round: u64) -> bool {
        match (self.last_generation, self.last_round) {
            (None, None) => true,
            (Some(last_generation), _) if generation > last_generation => true,
            (Some(last_generation), Some(last_round)) if generation == last_generation => {
                last_round
                    .checked_add(1)
                    .is_some_and(|next_round| round == next_round)
            }
            _ => false,
        }
    }

    pub fn next_generation_round(&self) -> Option<(u64, u64)> {
        self.last_generation
            .zip(self.last_round)
            .and_then(|(generation, round)| round.checked_add(1).map(|next| (generation, next)))
    }

    pub fn last_generation_round(&self) -> Option<(u64, u64)> {
        self.last_generation.zip(self.last_round)
    }

    pub fn accept_generation_round(
        &mut self,
        generation: u64,
        round: u64,
        authenticated: bool,
    ) -> bool {
        if !authenticated {
            self.streak = 0;
            self.last_round = None;
            self.last_generation = None;
            return false;
        }
        if !self.accepts_generation_round(generation, round) {
            return self.complete();
        }
        if self.last_generation.is_none()
            || self
                .last_generation
                .is_some_and(|last_generation| generation > last_generation)
        {
            self.streak = 1;
        } else {
            self.streak = self.streak.saturating_add(1);
        }
        self.last_generation = Some(generation);
        self.last_round = Some(round);
        self.complete()
    }

    pub const fn streak(&self) -> usize {
        self.streak
    }

    pub const fn required_rounds(&self) -> usize {
        self.required_rounds
    }

    pub const fn complete(&self) -> bool {
        self.streak >= self.required_rounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendezvous() -> RendezvousContext {
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "localhost", [0x44; 32]).unwrap()
    }

    #[test]
    fn rendezvous_rejects_empty_boundary_values() {
        assert_eq!(
            RendezvousContext::new("", "localhost"),
            Err(RendezvousError::InvalidAddress)
        );
        assert_eq!(
            RendezvousContext::new("127.0.0.1:4545", ""),
            Err(RendezvousError::InvalidBootstrap)
        );
        assert_eq!(
            RendezvousContext::new_with_nonce("127.0.0.1:4545", "localhost", Vec::new()),
            Err(RendezvousError::InvalidBootstrap)
        );
    }

    #[test]
    fn rendezvous_payload_is_prb2_and_rejects_old_wire() {
        let rendezvous = rendezvous();
        let payload = rendezvous.encode_board_payload();
        assert!(payload.starts_with(b"PRB2"));
        assert_eq!(
            RendezvousContext::decode_board_payload(&payload),
            Ok(rendezvous)
        );
        assert_eq!(
            RendezvousContext::decode_board_payload(b"PDP1-old-wire"),
            Err(ProtocolError::UnsupportedVersion)
        );
    }

    #[test]
    fn wake_time_agreement_uses_symmetric_offset_and_uncertainty() {
        let nonce = [0x66; 32];
        let agreement =
            WakeTimeAgreement::negotiate(nonce, 1_000, 1_100, 1_110, 1_010, 5, 1_000).unwrap();

        assert_eq!(agreement.operator_offset_millis(), 50);
        assert_eq!(agreement.endpoint_offset_millis(), -50);
        assert_eq!(agreement.uncertainty_millis(), 5);

        let operator_window = agreement.shared_window(ClockRole::Operator, 1_005).unwrap();
        let endpoint_window = agreement.shared_window(ClockRole::Endpoint, 1_105).unwrap();
        assert_eq!(operator_window, endpoint_window);
        assert_eq!(operator_window.earliest_millis(), 1_050);
        assert_eq!(operator_window.latest_millis(), 1_060);
    }

    #[test]
    fn wake_time_agreement_rounding_windows_contain_the_true_shared_instant() {
        let nonce = [0x68; 32];
        for offset in -3..=3 {
            for network_delay in 0..=4 {
                let operator_sent = 10_000;
                let first_leg = network_delay / 2;
                let second_leg = network_delay - first_leg;
                let endpoint_received = operator_sent + first_leg + offset;
                let endpoint_sent = endpoint_received + 2;
                let operator_received = operator_sent + first_leg + 2 + second_leg;
                let agreement = WakeTimeAgreement::negotiate(
                    nonce,
                    operator_sent,
                    endpoint_received,
                    endpoint_sent,
                    operator_received,
                    0,
                    1_000,
                )
                .expect("agreement");

                let operator_local = operator_sent + first_leg + 1;
                let endpoint_local = operator_local + offset;
                let true_shared_twice = 2 * i128::from(operator_local) + i128::from(offset);
                for (role, local) in [
                    (ClockRole::Operator, operator_local),
                    (ClockRole::Endpoint, endpoint_local),
                ] {
                    let window = agreement.shared_window(role, local).unwrap();
                    assert!(
                        2 * i128::from(window.earliest_millis()) <= true_shared_twice
                            && true_shared_twice
                                <= 2 * i128::from(window.latest_millis()),
                        "offset={offset}, network_delay={network_delay}, role={role:?}, window={window:?}, true_shared_twice={true_shared_twice}"
                    );
                }
            }
        }
    }

    #[test]
    fn wake_time_agreement_rounding_preserves_audit_overlap() {
        let agreement =
            WakeTimeAgreement::negotiate([1; 32], 1_000, 1_001, 1_001, 1_000, 0, 1_000).unwrap();

        assert_eq!(agreement.uncertainty_millis(), 1);
        let operator_window = agreement.shared_window(ClockRole::Operator, 1_000).unwrap();
        let endpoint_window = agreement.shared_window(ClockRole::Endpoint, 1_001).unwrap();
        assert!(
            operator_window.earliest_millis() <= endpoint_window.latest_millis()
                && endpoint_window.earliest_millis() <= operator_window.latest_millis()
        );
    }

    #[test]
    fn action_validity_requires_the_agreed_basis_and_full_uncertainty_window() {
        let nonce = [0x77; 32];
        let agreement =
            WakeTimeAgreement::negotiate(nonce, 1_000, 1_100, 1_110, 1_010, 5, 1_000).unwrap();
        let action = ActionValidity::new("diagnose", 1, nonce, 1_050, 1_060).unwrap();
        agreement
            .accepts_action(&action, ClockRole::Operator, 1_005)
            .unwrap();

        let narrow = ActionValidity::new("diagnose", 1, nonce, 1_051, 1_059).unwrap();
        assert_eq!(
            agreement.accepts_action(&narrow, ClockRole::Operator, 1_005),
            Err(TimeAgreementError::ActionOutsideWindow)
        );
        let wrong_basis = ActionValidity::new("diagnose", 1, [0x78; 32], 1_050, 1_060).unwrap();
        assert_eq!(
            agreement.accepts_action(&wrong_basis, ClockRole::Operator, 1_005),
            Err(TimeAgreementError::ActionBasisMismatch)
        );

        let session_window = agreement.action_window().unwrap();
        assert_eq!(session_window.earliest_millis(), 1_050);
        assert_eq!(session_window.latest_millis(), 2_055);
    }

    #[test]
    fn action_validity_rejects_non_header_safe_ids() {
        let nonce = [0x78; 32];
        let valid = format!("{} \t", "a".repeat(253));
        assert_eq!(valid.len(), 255);
        assert!(ActionValidity::new(valid, 1, nonce, 1, 2).is_ok());

        for action_id in ["", "\0", "\n", "\r", "\x7f", "\u{80}"] {
            assert_eq!(
                ActionValidity::new(action_id, 1, nonce, 1, 2),
                Err(TimeAgreementError::InvalidActionId)
            );
        }
        assert_eq!(
            ActionValidity::new("a".repeat(256), 1, nonce, 1, 2),
            Err(TimeAgreementError::InvalidActionId)
        );
    }

    #[test]
    fn portal_channel_validates_width_and_text_boundaries() {
        let channel =
            |required_rounds| PortalChannel::new("target", "domain", [0x11; 32], required_rounds);

        assert_eq!(channel(0), Err(ChannelError::InvalidRequiredRounds));
        assert!(channel(1).is_ok());
        assert!(channel(4).is_ok());
        assert_eq!(channel(5), Err(ChannelError::InvalidRequiredRounds));
        assert_eq!(
            PortalChannel::new("a".repeat(256), "domain", [0x11; 32], 1),
            Err(ChannelError::TextTooLong {
                field: "id",
                actual: 256,
            })
        );
        assert_eq!(
            PortalChannel::new("target", "d".repeat(256), [0x11; 32], 1),
            Err(ChannelError::TextTooLong {
                field: "domain",
                actual: 256,
            })
        );
        assert!(PortalChannel::new("é".repeat(127), "domain", [0x11; 32], 1).is_ok());
        assert_eq!(
            PortalChannel::new("target", "é".repeat(128), [0x11; 32], 1),
            Err(ChannelError::TextTooLong {
                field: "domain",
                actual: 256,
            })
        );
    }

    #[test]
    fn continuous_decryption_requires_an_unbroken_streak() {
        let mut decryption = ContinuousDecryption::new(3).unwrap();

        assert!(!decryption.accept(true));
        assert!(!decryption.accept(true));
        assert!(decryption.accept(true));
        assert_eq!(decryption.streak(), 3);
        assert!(!decryption.accept(false));
        assert_eq!(decryption.streak(), 0);
        assert!(!decryption.complete());
    }

    #[test]
    fn continuous_decryption_transition_table_matches_the_predicate() {
        struct Transition {
            generation: u64,
            round: u64,
            authenticated: bool,
            predicate: bool,
            complete: bool,
            streak: usize,
            last: Option<(u64, u64)>,
        }

        let transitions = [
            Transition {
                generation: 10,
                round: 20,
                authenticated: true,
                predicate: true,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 20,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 22,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 19,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 21,
                authenticated: true,
                predicate: true,
                complete: true,
                streak: 2,
                last: Some((10, 21)),
            },
            Transition {
                generation: 9,
                round: 0,
                authenticated: true,
                predicate: false,
                complete: true,
                streak: 2,
                last: Some((10, 21)),
            },
            Transition {
                generation: 11,
                round: 0,
                authenticated: true,
                predicate: true,
                complete: false,
                streak: 1,
                last: Some((11, 0)),
            },
            Transition {
                generation: 11,
                round: 1,
                authenticated: false,
                predicate: true,
                complete: false,
                streak: 0,
                last: None,
            },
            Transition {
                generation: u64::MAX,
                round: u64::MAX,
                authenticated: true,
                predicate: true,
                complete: false,
                streak: 1,
                last: Some((u64::MAX, u64::MAX)),
            },
            Transition {
                generation: u64::MAX,
                round: u64::MAX,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((u64::MAX, u64::MAX)),
            },
        ];
        let mut decryption = ContinuousDecryption::new(2).unwrap();

        for transition in transitions {
            assert_eq!(
                decryption.accepts_generation_round(transition.generation, transition.round),
                transition.predicate
            );
            let completed = decryption.accept_generation_round(
                transition.generation,
                transition.round,
                transition.authenticated,
            );
            assert_eq!(completed, transition.complete);
            assert_eq!(decryption.streak(), transition.streak);
            assert_eq!(decryption.last_generation_round(), transition.last);
        }
        assert_eq!(decryption.next_generation_round(), None);
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProtocolPayload(Vec<u8>);

impl std::fmt::Debug for ProtocolPayload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProtocolPayload")
            .field("len", &self.0.len())
            .finish()
    }
}

impl ProtocolPayload {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub trait PacketCodec {
    type Error;

    fn encode(
        &self,
        endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error>;

    fn decode(
        &self,
        endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error>;
}
