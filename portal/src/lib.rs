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
    BOARD_ENDPOINT_COUNT, BOARD_SLOT_COUNT, MAX_PACKET_BYTES,
};
pub use discovery::{
    AuthenticatedDiscovery, DiscoveryError, PortalChannelCodec, Publication, PublicationRegistry,
    MAX_BOOTSTRAP_BYTES as MAX_DISCOVERY_BOOTSTRAP_BYTES,
    MAX_MESSAGE_BYTES as MAX_DISCOVERY_MESSAGE_BYTES,
    MAX_PACKET_BYTES as MAX_DISCOVERY_PACKET_BYTES, PDP_MAGIC,
};
pub use quorum::{
    select_contiguous_block, ContiguousBlock, QuorumAccumulator, QuorumObservation,
    RoundAssignment, RoundCandidate,
};
pub use session::{
    PeerDiscovery, PortalSession, PortalSessionError, PortalSessionRole, PortalSessionState,
};

pub use transport::{
    observed_network_restrictions, probe_board_reads, probe_board_roundtrip, BoardAddressAttempt,
    BoardAddressFamily, BoardAddressOutcome, BoardConfig, BoardDiscoveryError,
    BoardNetworkRestriction, BoardNodeIdentity, BoardReadObservation, BoardReadState,
    BoardRendezvousProvider, BoardRoundtripObservation, BoardServerTarget,
};
pub use trust::*;
pub use tunnel::{
    client_config, collect_client_body, collect_server_body, finish_server_stream,
    ClientRequestStream, IncomingPortalConnection, PortalClientSession, PortalListener,
    PortalServerRequest, PortalServerSession, ServerRequestStream, TunnelError, TunnelFailure,
    ACTION_EXPIRES_HEADER, ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
    BOOTSTRAP_DIGEST_HEADER, DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS,
    DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS, SESSION_NONCE_HEADER, SESSION_PROOF_HEADER,
    TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER, TIME_ENDPOINT_SENT_HEADER,
    TIME_OPERATOR_RECEIVED_HEADER, TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};

use std::net::SocketAddr;

use trust::{
    CanonicalName as TrustCanonicalName, RendezvousBootstrap as TrustRendezvousBootstrap,
    RendezvousBootstrapError as TrustRendezvousBootstrapError,
    RENDEZVOUS_MAGIC as TRUST_RENDEZVOUS_MAGIC,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portal;

impl Portal {
    pub const fn new() -> Self {
        Self
    }

    pub const fn phase(self) -> Phase {
        Phase::Ready
    }
}

impl Default for Portal {
    fn default() -> Self {
        Self::new()
    }
}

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
        let bootstrap = TrustRendezvousBootstrap::new(address, server_name.into(), session_nonce)
            .map_err(|_| RendezvousError::InvalidBootstrap)?;
        Ok(Self { bootstrap })
    }

    pub fn address(&self) -> SocketAddr {
        self.bootstrap.address()
    }

    pub fn server_name(&self) -> &str {
        self.bootstrap.server_name().as_str()
    }

    pub fn socket_address(&self) -> SocketAddr {
        self.bootstrap.address()
    }

    pub fn session_nonce(&self) -> &[u8] {
        self.bootstrap.session_nonce()
    }

    pub fn canonical_server_name(&self) -> &TrustCanonicalName {
        self.bootstrap.server_name()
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
            Self::InvalidActionId => "action id is empty",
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
        // tunnel.md §Time negotiation rounds one-way uncertainty upward when halving an odd network delay.
        let network_uncertainty = (network_delay + 1) / 2;
        let uncertainty = i128::from(clock_uncertainty_millis) + network_uncertainty;
        if uncertainty > i128::from(u64::MAX) {
            return Err(TimeAgreementError::InvalidClockUncertainty);
        }

        // The offset is endpoint clock minus operator clock. The shared basis
        // is the midpoint, so each side applies half of that offset.
        let offset_numerator = (i128::from(endpoint_received_millis)
            - i128::from(operator_sent_millis))
            + (i128::from(endpoint_sent_millis) - i128::from(operator_received_millis));
        let endpoint_minus_operator = offset_numerator / 2;
        let operator_offset = endpoint_minus_operator.div_euclid(2);
        let endpoint_offset = -operator_offset;
        let midpoint_operator =
            (i128::from(operator_sent_millis) + i128::from(operator_received_millis)) / 2;
        let established = midpoint_operator + operator_offset;
        let valid_until = established + i128::from(lifetime_millis);
        if established < i128::from(i64::MIN)
            || established > i128::from(i64::MAX)
            || valid_until < i128::from(i64::MIN)
            || valid_until > i128::from(i64::MAX)
            || operator_offset < i128::from(i64::MIN)
            || operator_offset > i128::from(i64::MAX)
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
        if action_id.is_empty() {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardMovement;

#[derive(Clone, PartialEq, Eq)]
pub struct WakeNegotiation {
    rendezvous: RendezvousContext,
}

impl std::fmt::Debug for WakeNegotiation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WakeNegotiation")
            .field("rendezvous", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TunnelHandshake {
    rendezvous: RendezvousContext,
}

impl std::fmt::Debug for TunnelHandshake {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TunnelHandshake")
            .field("rendezvous", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RescueSession {
    rendezvous: RendezvousContext,
}

impl std::fmt::Debug for RescueSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RescueSession")
            .field("rendezvous", &"<redacted>")
            .finish()
    }
}

impl BoardMovement {
    pub const fn new() -> Self {
        Self
    }

    pub fn negotiate(self, rendezvous: RendezvousContext) -> WakeNegotiation {
        WakeNegotiation { rendezvous }
    }
}

impl Default for BoardMovement {
    fn default() -> Self {
        Self::new()
    }
}

impl WakeNegotiation {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }

    pub fn begin_tunnel(self) -> TunnelHandshake {
        TunnelHandshake {
            rendezvous: self.rendezvous,
        }
    }
}

impl TunnelHandshake {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }

    pub fn establish(self) -> RescueSession {
        RescueSession {
            rendezvous: self.rendezvous,
        }
    }

    pub fn bind<P: ProtocolProfile>(self, profile: P) -> ProtocolSession<P> {
        ProtocolSession {
            handshake: self,
            profile,
        }
    }
}

impl RescueSession {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    UnsupportedVersion,
    InvalidMessage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolHint {
    identifier: String,
    version: String,
    encoding: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolHintError {
    EmptyIdentifier,
    EmptyVersion,
    EmptyEncoding,
}

impl std::fmt::Display for ProtocolHintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::EmptyIdentifier => "protocol hint identifier is empty",
            Self::EmptyVersion => "protocol hint version is empty",
            Self::EmptyEncoding => "protocol hint encoding is empty",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ProtocolHintError {}

impl ProtocolHint {
    pub fn new(
        identifier: impl Into<String>,
        version: impl Into<String>,
        encoding: impl Into<String>,
    ) -> Result<Self, ProtocolHintError> {
        let identifier = identifier.into();
        let version = version.into();
        let encoding = encoding.into();
        if identifier.is_empty() {
            return Err(ProtocolHintError::EmptyIdentifier);
        }
        if version.is_empty() {
            return Err(ProtocolHintError::EmptyVersion);
        }
        if encoding.is_empty() {
            return Err(ProtocolHintError::EmptyEncoding);
        }
        Ok(Self {
            identifier,
            version,
            encoding,
        })
    }

    pub fn identifier(&self) -> &str {
        &self.identifier
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn encoding(&self) -> &str {
        &self.encoding
    }

    pub fn is_compatible_with(&self, other: &Self) -> bool {
        self == other
    }
}

pub trait ProtocolProfile {
    fn hint(&self) -> &ProtocolHint;
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProtocolSession<P> {
    handshake: TunnelHandshake,
    profile: P,
}

impl<P> std::fmt::Debug for ProtocolSession<P> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProtocolSession")
            .field("handshake", &"<redacted>")
            .field("profile", &"<redacted>")
            .finish()
    }
}

pub const PORTAL_CHANNEL_KEY_LENGTH: usize = CHANNEL_SECRET_LENGTH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    EmptyId,
    EmptyDomain,
    InvalidKeyLength { actual: usize },
    InvalidRequiredRounds,
    EntropyUnavailable,
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyId => formatter.write_str("portal channel id is empty"),
            Self::EmptyDomain => formatter.write_str("portal channel domain is empty"),
            Self::InvalidKeyLength { actual } => write!(
                formatter,
                "portal channel key has {actual} bytes, expected {PORTAL_CHANNEL_KEY_LENGTH}"
            ),
            Self::InvalidRequiredRounds => {
                formatter.write_str("portal channel requires at least one decryption round")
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
        if required_rounds == 0 {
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

    pub fn accept(&mut self, authenticated: bool) -> bool {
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
                round == last_round.saturating_add(1)
            }
            _ => false,
        }
    }

    pub fn next_generation_round(&self) -> Option<(u64, u64)> {
        self.last_generation
            .zip(self.last_round)
            .map(|(generation, round)| (generation, round.saturating_add(1)))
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
        if self.last_generation == Some(generation) && self.last_round == Some(round) {
            return self.complete();
        }
        let contiguous = self.last_generation == Some(generation)
            && self
                .last_round
                .is_some_and(|last_round| round == last_round.saturating_add(1));
        if contiguous {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.streak = 1;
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

impl<P: ProtocolProfile> ProtocolSession<P> {
    pub fn hint(&self) -> &ProtocolHint {
        self.profile.hint()
    }

    pub fn rendezvous(&self) -> &RendezvousContext {
        self.handshake.rendezvous()
    }

    pub fn profile(&self) -> &P {
        &self.profile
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
    fn protocol_phases_consume_the_previous_phase() {
        let session = BoardMovement::new()
            .negotiate(rendezvous())
            .begin_tunnel()
            .establish();

        assert_eq!(session.rendezvous().server_name(), "localhost");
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
    fn continuous_decryption_ignores_duplicate_and_skipped_rounds() {
        let mut decryption = ContinuousDecryption::new(3).unwrap();

        assert!(!decryption.accept_generation_round(0, 4, true));
        assert!(!decryption.accept_generation_round(0, 4, true));
        assert!(!decryption.accept_generation_round(0, 6, true));
        assert!(!decryption.accept_generation_round(0, 7, true));
        assert!(decryption.accept_generation_round(0, 8, true));
    }

    #[test]
    fn protocol_hint_binds_a_compiled_profile() {
        struct TestProfile {
            hint: ProtocolHint,
        }

        impl ProtocolProfile for TestProfile {
            fn hint(&self) -> &ProtocolHint {
                &self.hint
            }
        }

        let hint = ProtocolHint::new("test.profile", "1", "test").unwrap();
        let profile = TestProfile { hint };
        let session = BoardMovement::new()
            .negotiate(rendezvous())
            .begin_tunnel()
            .bind(profile);

        assert_eq!(session.hint().identifier(), "test.profile");
        assert!(session.hint().is_compatible_with(session.hint()));
    }

    #[test]
    fn protocol_hint_rejects_empty_identity_fields() {
        assert_eq!(
            ProtocolHint::new("", "1", "grpc"),
            Err(ProtocolHintError::EmptyIdentifier)
        );
        assert_eq!(
            ProtocolHint::new("portal.ping", "", "grpc"),
            Err(ProtocolHintError::EmptyVersion)
        );
        assert_eq!(
            ProtocolHint::new("portal.ping", "1", ""),
            Err(ProtocolHintError::EmptyEncoding)
        );
    }

    #[test]
    fn protocol_debug_redacts_bootstrap_nonce_key_and_payload_bytes() {
        struct DebugProfile {
            hint: ProtocolHint,
        }

        impl ProtocolProfile for DebugProfile {
            fn hint(&self) -> &ProtocolHint {
                &self.hint
            }
        }

        let nonce = [0x44; 32];
        let rendezvous =
            RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", nonce)
                .expect("rendezvous");
        let payload = ProtocolPayload::new(rendezvous.encode_board_payload());
        let agreement = WakeTimeAgreement::negotiate(nonce, 1_000, 1_100, 1_110, 1_010, 5, 1_000)
            .expect("agreement");
        let action = ActionValidity::new("diagnose", 1, nonce, 1_050, 1_060).expect("action");
        let channel = PortalChannel::new("audit", "portal.test", [0x55; 32], 2).expect("channel");
        let negotiation = BoardMovement::new().negotiate(rendezvous.clone());
        let handshake = negotiation.clone().begin_tunnel();
        let rescue = handshake.clone().establish();
        let peer_policy = PeerPolicy::new(
            "endpoint.test",
            [0x11; 32],
            DiscoveryDecryptionKey::from_bytes([0x22; 32]).public_key(),
            DiscoverySigningKey::from_bytes([0x33; 32])
                .verifying_key()
                .to_bytes(),
            Vec::new(),
        )
        .expect("peer policy");
        let discovered = DiscoveredRendezvous::new(rendezvous.clone(), 1, 1, peer_policy);
        let session = handshake.clone().bind(DebugProfile {
            hint: ProtocolHint::new("test.profile", "1", "test").expect("hint"),
        });

        let debug_values = [
            format!("{rendezvous:?}"),
            format!("{payload:?}"),
            format!("{agreement:?}"),
            format!("{action:?}"),
            format!("{channel:?}"),
            format!("{discovered:?}"),
            format!("{negotiation:?}"),
            format!("{handshake:?}"),
            format!("{rescue:?}"),
            format!("{session:?}"),
        ];
        for debug in debug_values {
            assert!(!debug.contains("44".repeat(32).as_str()));
            assert!(!debug.contains("55".repeat(32).as_str()));
            assert!(!debug.contains("127.0.0.1"));
            assert!(!debug.contains("endpoint.test"));
        }
        assert!(format!("{payload:?}").contains("len: 60"));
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
