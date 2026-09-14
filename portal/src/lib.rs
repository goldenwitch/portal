#![forbid(unsafe_code)]

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    Key, XChaCha20Poly1305, XNonce,
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::BTreeMap;

use prost::Message;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendezvousContext {
    address: String,
    server_name: String,
    certificate_der: Vec<u8>,
    session_nonce: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendezvousError {
    EmptyAddress,
    EmptyServerName,
    EmptyCertificate,
    InvalidSessionNonce,
    EntropyUnavailable,
}

impl std::fmt::Display for RendezvousError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::EmptyAddress => "rendezvous address is empty",
            Self::EmptyServerName => "rendezvous server name is empty",
            Self::EmptyCertificate => "rendezvous certificate is empty",
            Self::InvalidSessionNonce => "rendezvous session nonce must be 32 bytes",
            Self::EntropyUnavailable => "rendezvous session entropy is unavailable",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for RendezvousError {}

impl RendezvousContext {
    pub fn new(
        address: impl Into<String>,
        server_name: impl Into<String>,
        certificate_der: impl Into<Vec<u8>>,
    ) -> Result<Self, RendezvousError> {
        let mut session_nonce = [0u8; 32];
        getrandom::fill(&mut session_nonce).map_err(|_| RendezvousError::EntropyUnavailable)?;
        Self::new_with_nonce(address, server_name, certificate_der, session_nonce)
    }

    pub fn new_with_nonce(
        address: impl Into<String>,
        server_name: impl Into<String>,
        certificate_der: impl Into<Vec<u8>>,
        session_nonce: impl AsRef<[u8]>,
    ) -> Result<Self, RendezvousError> {
        let address = address.into();
        let server_name = server_name.into();
        let certificate_der = certificate_der.into();
        let session_nonce = session_nonce.as_ref();
        if address.is_empty() {
            return Err(RendezvousError::EmptyAddress);
        }
        if server_name.is_empty() {
            return Err(RendezvousError::EmptyServerName);
        }
        if certificate_der.is_empty() {
            return Err(RendezvousError::EmptyCertificate);
        }
        if session_nonce.len() != 32 {
            return Err(RendezvousError::InvalidSessionNonce);
        }
        Ok(Self {
            address,
            server_name,
            certificate_der,
            session_nonce: session_nonce.to_vec(),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate_der
    }

    pub fn session_nonce(&self) -> &[u8] {
        &self.session_nonce
    }

    pub fn encode_board_payload(&self) -> Vec<u8> {
        RendezvousAnnouncement {
            address: self.address.clone(),
            server_name: self.server_name.clone(),
            certificate_der: self.certificate_der.clone(),
            session_nonce: self.session_nonce.clone(),
        }
        .encode_to_vec()
    }

    pub fn decode_board_payload(payload: &[u8]) -> Result<Self, ProtocolError> {
        let announcement =
            RendezvousAnnouncement::decode(payload).map_err(|_| ProtocolError::InvalidMessage)?;
        Self::new_with_nonce(
            announcement.address,
            announcement.server_name,
            announcement.certificate_der,
            announcement.session_nonce,
        )
        .map_err(|_| ProtocolError::InvalidMessage)
    }
}

#[derive(Clone, PartialEq, Message)]
struct RendezvousAnnouncement {
    #[prost(string, tag = "1")]
    address: String,
    #[prost(string, tag = "2")]
    server_name: String,
    #[prost(bytes, tag = "3")]
    certificate_der: Vec<u8>,
    #[prost(bytes, tag = "4")]
    session_nonce: Vec<u8>,
}

pub trait RendezvousProvider {
    type Error;

    fn resolve(&self) -> Result<RendezvousContext, Self::Error>;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeTimeAgreement {
    session_nonce: [u8; 32],
    operator_offset_millis: i64,
    endpoint_offset_millis: i64,
    uncertainty_millis: u64,
    established_at_shared_millis: i64,
    valid_until_shared_millis: i64,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionValidity {
    action_id: String,
    sequence: u64,
    session_nonce: [u8; 32],
    not_before_millis: i64,
    expires_at_millis: i64,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeNegotiation {
    rendezvous: RendezvousContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelHandshake {
    rendezvous: RendezvousContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescueSession {
    rendezvous: RendezvousContext,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSession<P> {
    handshake: TunnelHandshake,
    profile: P,
}

pub const PORTAL_CHANNEL_KEY_LENGTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    EmptyId,
    EmptyDomain,
    InvalidKeyLength { actual: usize },
    InvalidKeyHex,
    InvalidEntropyLength { actual: usize },
    InvalidRequiredRounds,
    EntropyUnavailable,
    EncryptionFailed,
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
            Self::InvalidKeyHex => formatter.write_str("portal channel key is not valid hex"),
            Self::InvalidEntropyLength { actual } => write!(
                formatter,
                "portal entropy has {actual} bytes, expected {PORTAL_CHANNEL_KEY_LENGTH}"
            ),
            Self::InvalidRequiredRounds => {
                formatter.write_str("portal channel requires at least one decryption round")
            }
            Self::EntropyUnavailable => {
                formatter.write_str("portal channel entropy is unavailable")
            }
            Self::EncryptionFailed => formatter.write_str("portal channel encryption failed"),
        }
    }
}

impl std::error::Error for ChannelError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalChannel {
    id: String,
    domain: String,
    key: [u8; PORTAL_CHANNEL_KEY_LENGTH],
    required_rounds: usize,
    generation: u64,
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

    pub fn from_key_hex(
        id: impl Into<String>,
        domain: impl Into<String>,
        key_hex: &str,
        required_rounds: usize,
    ) -> Result<Self, ChannelError> {
        if key_hex.len() != PORTAL_CHANNEL_KEY_LENGTH * 2 {
            return Err(ChannelError::InvalidKeyHex);
        }
        let mut key = [0u8; PORTAL_CHANNEL_KEY_LENGTH];
        for (index, pair) in key_hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            key[index] = (hex_value(pair[0])? << 4) | hex_value(pair[1])?;
        }
        Self::new(id, domain, key, required_rounds)
    }

    pub fn from_entropy(
        id: impl Into<String>,
        domain: impl Into<String>,
        entropy: impl AsRef<[u8]>,
        required_rounds: usize,
    ) -> Result<Self, ChannelError> {
        let entropy = entropy.as_ref();
        if entropy.len() != PORTAL_CHANNEL_KEY_LENGTH {
            return Err(ChannelError::InvalidEntropyLength {
                actual: entropy.len(),
            });
        }
        let id = id.into();
        let domain = domain.into();
        let mut info = Vec::with_capacity(domain.len() + id.len() + 1);
        info.extend_from_slice(domain.as_bytes());
        info.push(0);
        info.extend_from_slice(id.as_bytes());
        let derivation = Hkdf::<Sha256>::new(Some(b"portal.channel.v1"), entropy);
        let mut key = [0u8; PORTAL_CHANNEL_KEY_LENGTH];
        derivation
            .expand(&info, &mut key)
            .expect("32-byte HKDF output is valid");
        Self::new(id, domain, key, required_rounds)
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

    pub fn key_hex(&self) -> String {
        hex_encode(&self.key)
    }

    pub fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    pub fn with_random_generation(mut self) -> Result<Self, ChannelError> {
        let mut generation = [0u8; 8];
        getrandom::fill(&mut generation).map_err(|_| ChannelError::EntropyUnavailable)?;
        self.generation = u64::from_le_bytes(generation);
        Ok(self)
    }

    pub fn session_proof(&self, session_nonce: &[u8], role: &str) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.key)
            .expect("HMAC accepts a 32-byte Portal channel key");
        mac.update(b"portal.tunnel.auth.v1");
        mac.update(session_nonce);
        mac.update(&[0]);
        mac.update(role.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut proof = [0u8; 32];
        proof.copy_from_slice(&bytes);
        proof
    }

    pub fn session_proof_hex(&self, session_nonce: &[u8], role: &str) -> String {
        hex_encode(&self.session_proof(session_nonce, role))
    }

    pub fn codec(&self, round: u64) -> PortalChannelCodec<'_> {
        PortalChannelCodec {
            channel: self,
            round,
            generation: self.generation,
        }
    }
}

pub struct PortalChannelCodec<'a> {
    channel: &'a PortalChannel,
    round: u64,
    generation: u64,
}

impl<'a> PortalChannelCodec<'a> {
    fn nonce(&self, endpoint: BoardEndpoint) -> [u8; 24] {
        let mut nonce = [0u8; 24];
        nonce[..8].copy_from_slice(&self.round.to_le_bytes());
        nonce[8..16].copy_from_slice(&self.generation.to_le_bytes());
        nonce[16..].copy_from_slice(&(endpoint.index() as u64).to_le_bytes());
        nonce
    }

    fn aad(&self, endpoint: BoardEndpoint) -> Vec<u8> {
        let mut aad = Vec::with_capacity(self.channel.domain.len() + self.channel.id.len() + 3);
        aad.extend_from_slice(self.channel.domain.as_bytes());
        aad.push(0);
        aad.extend_from_slice(self.channel.id.as_bytes());
        aad.push(0);
        aad.push(endpoint.index() as u8);
        aad
    }

    pub fn decode_with_round(
        &self,
        endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<(u64, ProtocolPayload)>, ChannelError> {
        Ok(self
            .decode_with_generation(endpoint, packet)?
            .map(|(_, round, payload)| (round, payload)))
    }

    pub fn decode_with_generation(
        &self,
        endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<(u64, u64, ProtocolPayload)>, ChannelError> {
        if packet.as_bytes().len() < 24 {
            return Ok(None);
        }
        let round = u64::from_le_bytes(
            packet.as_bytes()[..8]
                .try_into()
                .expect("a packet with 24 bytes has an eight-byte round"),
        );
        let generation = u64::from_le_bytes(
            packet.as_bytes()[8..16]
                .try_into()
                .expect("a packet with 24 bytes has an eight-byte generation"),
        );
        let cipher = XChaCha20Poly1305::new(Key::from_slice(&self.channel.key));
        let plaintext = cipher
            .decrypt(
                XNonce::from_slice(&packet.as_bytes()[..24]),
                Payload {
                    msg: &packet.as_bytes()[24..],
                    aad: &self.aad(endpoint),
                },
            )
            .ok();
        Ok(plaintext.map(|bytes| (generation, round, ProtocolPayload::new(bytes))))
    }
}

impl PacketCodec for PortalChannelCodec<'_> {
    type Error = ChannelError;

    fn encode(
        &self,
        endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error> {
        let cipher = XChaCha20Poly1305::new(Key::from_slice(&self.channel.key));
        let nonce = self.nonce(endpoint);
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: payload.as_bytes(),
                    aad: &self.aad(endpoint),
                },
            )
            .map_err(|_| ChannelError::EncryptionFailed)?;
        let mut packet = nonce.to_vec();
        packet.extend_from_slice(&ciphertext);
        Ok(BoardPacket::new(packet))
    }

    fn decode(
        &self,
        endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error> {
        Ok(self
            .decode_with_round(endpoint, packet)?
            .map(|(_, payload)| payload))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkError {
    EmptyTotal,
    IndexOutOfRange { index: u32, total: u32 },
    InvalidEncoding,
}

impl std::fmt::Display for ChunkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyTotal => formatter.write_str("portal chunk total is zero"),
            Self::IndexOutOfRange { index, total } => {
                write!(
                    formatter,
                    "portal chunk index {index} is outside total {total}"
                )
            }
            Self::InvalidEncoding => formatter.write_str("portal chunk encoding is invalid"),
        }
    }
}

impl std::error::Error for ChunkError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelChunk {
    index: u32,
    total: u32,
    payload: ProtocolPayload,
}

impl ChannelChunk {
    pub fn new(index: u32, total: u32, payload: ProtocolPayload) -> Result<Self, ChunkError> {
        if total == 0 {
            return Err(ChunkError::EmptyTotal);
        }
        if index >= total {
            return Err(ChunkError::IndexOutOfRange { index, total });
        }
        Ok(Self {
            index,
            total,
            payload,
        })
    }

    pub const fn index(&self) -> u32 {
        self.index
    }

    pub const fn total(&self) -> u32 {
        self.total
    }

    pub fn payload(&self) -> &ProtocolPayload {
        &self.payload
    }

    pub fn encode_payload(&self) -> ProtocolPayload {
        let mut bytes = Vec::with_capacity(12 + self.payload.as_bytes().len());
        bytes.extend_from_slice(b"PCH1");
        bytes.extend_from_slice(&self.index.to_le_bytes());
        bytes.extend_from_slice(&self.total.to_le_bytes());
        bytes.extend_from_slice(self.payload.as_bytes());
        ProtocolPayload::new(bytes)
    }

    pub fn decode_payload(payload: &ProtocolPayload) -> Result<Self, ChunkError> {
        let bytes = payload.as_bytes();
        if bytes.len() < 12 || &bytes[..4] != b"PCH1" {
            return Err(ChunkError::InvalidEncoding);
        }
        let index = u32::from_le_bytes(
            bytes[4..8]
                .try_into()
                .map_err(|_| ChunkError::InvalidEncoding)?,
        );
        let total = u32::from_le_bytes(
            bytes[8..12]
                .try_into()
                .map_err(|_| ChunkError::InvalidEncoding)?,
        );
        Self::new(index, total, ProtocolPayload::new(bytes[12..].to_vec()))
    }
}

#[derive(Debug, Default)]
pub struct ChunkReconstructor {
    total: Option<u32>,
    chunks: BTreeMap<u32, ProtocolPayload>,
    invalid: bool,
}

impl ChunkReconstructor {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Reconstructor for ChunkReconstructor {
    type Output = Option<ProtocolPayload>;
    type Error = ChunkError;

    fn accept(
        &mut self,
        _endpoint: BoardEndpoint,
        payload: ProtocolPayload,
    ) -> Result<(), Self::Error> {
        let chunk = match ChannelChunk::decode_payload(&payload) {
            Ok(chunk) => chunk,
            Err(_) => {
                self.invalid = true;
                return Ok(());
            }
        };
        if self.total.is_some_and(|total| total != chunk.total) {
            self.invalid = true;
            return Ok(());
        }
        self.total = Some(chunk.total);
        if let Some(existing) = self.chunks.get(&chunk.index) {
            if existing != &chunk.payload {
                self.invalid = true;
            }
        } else {
            self.chunks.insert(chunk.index, chunk.payload);
        }
        Ok(())
    }

    fn finish(self) -> Result<Self::Output, Self::Error> {
        let Some(total) = self.total else {
            return Ok(None);
        };
        if self.invalid || self.chunks.len() != total as usize {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        for index in 0..total {
            let Some(payload) = self.chunks.get(&index) else {
                return Ok(None);
            };
            bytes.extend_from_slice(payload.as_bytes());
        }
        Ok(Some(ProtocolPayload::new(bytes)))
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

    pub fn accept_round(&mut self, round: u64, authenticated: bool) -> bool {
        self.accept_generation_round(0, round, authenticated)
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

    pub const fn complete(&self) -> bool {
        self.streak >= self.required_rounds
    }
}

fn hex_value(byte: u8) -> Result<u8, ChannelError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(ChannelError::InvalidKeyHex),
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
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
        RendezvousContext::new("127.0.0.1:4545", "localhost", vec![1, 2, 3]).unwrap()
    }

    #[test]
    fn board_endpoint_service_owns_one_replaceable_packet() {
        let profile = BoardProfile::standard();
        let endpoint = profile.endpoint(3).unwrap();
        let mut service = BoardEndpointService::new(endpoint);

        assert_eq!(service.endpoint(), endpoint);
        assert_eq!(service.read(), None);

        service.post(BoardPacket::new(vec![1]));
        assert_eq!(service.read(), Some(BoardPacket::new(vec![1])));

        service.post(BoardPacket::new(vec![2]));
        assert_eq!(service.read(), Some(BoardPacket::new(vec![2])));
    }

    #[test]
    fn board_order_rejects_an_unknown_endpoint() {
        let mut endpoints = BoardProfile::standard().endpoints().to_vec();
        endpoints[0] = BoardEndpoint(BOARD_ENDPOINT_COUNT as u8);

        assert_eq!(
            BoardOrder::from_endpoints(&endpoints),
            Err(BoardOrderError::UnknownEndpoint {
                index: BOARD_ENDPOINT_COUNT
            })
        );
    }

    #[test]
    fn rendezvous_rejects_empty_boundary_values() {
        assert_eq!(
            RendezvousContext::new("", "localhost", vec![1]),
            Err(RendezvousError::EmptyAddress)
        );
        assert_eq!(
            RendezvousContext::new("127.0.0.1:4545", "", vec![1]),
            Err(RendezvousError::EmptyServerName)
        );
        assert_eq!(
            RendezvousContext::new("127.0.0.1:4545", "localhost", Vec::new()),
            Err(RendezvousError::EmptyCertificate)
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
    fn portal_channel_accepts_recorded_wire_vector_and_rejects_wrong_identity() {
        let endpoint = BoardProfile::standard().endpoint(3).unwrap();
        let payload = ProtocolPayload::new(b"wake-round".to_vec());
        let channel = PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3).unwrap();
        let packet = BoardPacket::new(vec![
            7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 125, 125, 78,
            102, 114, 247, 203, 171, 170, 243, 91, 15, 65, 82, 124, 62, 236, 190, 146, 223, 164,
            237, 144, 142, 35, 142,
        ]);

        assert_eq!(
            channel.codec(7).decode(endpoint, &packet).unwrap(),
            Some(payload.clone())
        );
        let wrong_key = PortalChannel::new("target-a", "portal.wake.v1", [0x22; 32], 3).unwrap();
        assert_eq!(wrong_key.codec(7).decode(endpoint, &packet).unwrap(), None);
        let wrong_identity =
            PortalChannel::new("target-b", "portal.wake.v1", [0x11; 32], 3).unwrap();
        assert_eq!(
            wrong_identity.codec(7).decode(endpoint, &packet).unwrap(),
            None
        );
        assert_eq!(channel.key_hex().len(), PORTAL_CHANNEL_KEY_LENGTH * 2);
    }

    #[test]
    fn portal_channel_generation_separates_boots_and_rounds() {
        let endpoint = BoardProfile::standard().endpoint(3).unwrap();
        let payload = ProtocolPayload::new(b"wake-round".to_vec());
        let channel = PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 2).unwrap();
        let packet = channel
            .clone()
            .with_generation(7)
            .codec(2)
            .encode(endpoint, &payload)
            .unwrap();

        assert_eq!(
            channel
                .codec(0)
                .decode_with_generation(endpoint, &packet)
                .unwrap(),
            Some((7, 2, payload))
        );

        let mut decryption = ContinuousDecryption::new(2).unwrap();
        assert!(!decryption.accept_generation_round(7, 2, true));
        assert!(decryption.accept_generation_round(7, 3, true));
        assert!(!decryption.accept_generation_round(8, 4, true));
        assert!(decryption.accept_generation_round(8, 5, true));
    }

    #[test]
    fn portal_entropy_derives_a_stable_channel_key() {
        let first = PortalChannel::from_entropy(
            "target-a",
            "portal.wake.v1",
            [0x33; PORTAL_CHANNEL_KEY_LENGTH],
            3,
        )
        .unwrap();
        let second = PortalChannel::from_entropy(
            "target-a",
            "portal.wake.v1",
            [0x33; PORTAL_CHANNEL_KEY_LENGTH],
            3,
        )
        .unwrap();

        assert_eq!(first, second);
        assert_ne!(
            first.key_hex(),
            PortalChannel::from_entropy(
                "target-b",
                "portal.wake.v1",
                [0x33; PORTAL_CHANNEL_KEY_LENGTH],
                3,
            )
            .unwrap()
            .key_hex()
        );
    }

    #[test]
    fn session_proof_binds_nonce_and_role() {
        let channel =
            PortalChannel::from_entropy("target-a", "portal.wake.v1", [0x44; 32], 3).unwrap();
        let nonce = [0x55; 32];
        let operator = channel.session_proof(&nonce, "operator");
        let endpoint = channel.session_proof(&nonce, "endpoint");
        let other_nonce = channel.session_proof(&[0x56; 32], "operator");

        assert_ne!(operator, endpoint);
        assert_ne!(operator, other_nonce);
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

        assert!(!decryption.accept_round(4, true));
        assert!(!decryption.accept_round(4, true));
        assert!(!decryption.accept_round(6, true));
        assert!(!decryption.accept_round(7, true));
        assert!(decryption.accept_round(8, true));
    }

    #[test]
    fn chunk_reconstructor_attempts_all_chunks_in_any_order() {
        let mut reconstructor = ChunkReconstructor::new();
        let chunks = [
            ChannelChunk::new(2, 3, ProtocolPayload::new(b"c".to_vec())).unwrap(),
            ChannelChunk::new(0, 3, ProtocolPayload::new(b"a".to_vec())).unwrap(),
            ChannelChunk::new(1, 3, ProtocolPayload::new(b"b".to_vec())).unwrap(),
        ];
        for (endpoint, chunk) in chunks.iter().enumerate() {
            reconstructor
                .accept(BoardEndpoint(endpoint as u8), chunk.encode_payload())
                .unwrap();
        }

        assert_eq!(
            reconstructor.finish().unwrap(),
            Some(ProtocolPayload::new(b"abc".to_vec()))
        );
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
}

pub const BOARD_ENDPOINT_COUNT: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardEndpoint(u8);

impl BoardEndpoint {
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardProfile {
    endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
}

impl BoardProfile {
    pub const fn standard() -> Self {
        Self {
            endpoints: [
                BoardEndpoint(0),
                BoardEndpoint(1),
                BoardEndpoint(2),
                BoardEndpoint(3),
                BoardEndpoint(4),
                BoardEndpoint(5),
                BoardEndpoint(6),
                BoardEndpoint(7),
                BoardEndpoint(8),
                BoardEndpoint(9),
                BoardEndpoint(10),
                BoardEndpoint(11),
                BoardEndpoint(12),
                BoardEndpoint(13),
                BoardEndpoint(14),
                BoardEndpoint(15),
            ],
        }
    }

    pub const fn endpoints(&self) -> &[BoardEndpoint; BOARD_ENDPOINT_COUNT] {
        &self.endpoints
    }

    pub fn endpoint(&self, index: usize) -> Option<BoardEndpoint> {
        self.endpoints.get(index).copied()
    }

    pub fn order(&self) -> BoardOrder {
        BoardOrder::from_endpoints(&self.endpoints).expect("standard board profile is valid")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardOrder {
    endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardOrderError {
    WrongLength { expected: usize, actual: usize },
    UnknownEndpoint { index: usize },
    DuplicateEndpoint { index: usize },
}

impl std::fmt::Display for BoardOrderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongLength { expected, actual } => {
                write!(
                    formatter,
                    "board order needs {expected} endpoints, got {actual}"
                )
            }
            Self::UnknownEndpoint { index } => {
                write!(formatter, "board order contains unknown endpoint {index}")
            }
            Self::DuplicateEndpoint { index } => {
                write!(formatter, "board order repeats endpoint {index}")
            }
        }
    }
}

impl std::error::Error for BoardOrderError {}

impl BoardOrder {
    pub fn standard() -> Self {
        BoardProfile::standard().order()
    }

    pub fn from_endpoints(endpoints: &[BoardEndpoint]) -> Result<Self, BoardOrderError> {
        if endpoints.len() != BOARD_ENDPOINT_COUNT {
            return Err(BoardOrderError::WrongLength {
                expected: BOARD_ENDPOINT_COUNT,
                actual: endpoints.len(),
            });
        }

        let mut seen = [false; BOARD_ENDPOINT_COUNT];
        for &endpoint in endpoints {
            let index = endpoint.index();
            if index >= BOARD_ENDPOINT_COUNT {
                return Err(BoardOrderError::UnknownEndpoint { index });
            }
            if seen[index] {
                return Err(BoardOrderError::DuplicateEndpoint { index });
            }
            seen[index] = true;
        }

        let endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT] =
            endpoints
                .try_into()
                .map_err(|_| BoardOrderError::WrongLength {
                    expected: BOARD_ENDPOINT_COUNT,
                    actual: endpoints.len(),
                })?;
        Ok(Self { endpoints })
    }

    pub const fn endpoints(&self) -> &[BoardEndpoint; BOARD_ENDPOINT_COUNT] {
        &self.endpoints
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardPacket(Vec<u8>);

impl BoardPacket {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardEndpointService {
    endpoint: BoardEndpoint,
    current: Option<BoardPacket>,
}

impl BoardEndpointService {
    pub const fn new(endpoint: BoardEndpoint) -> Self {
        Self {
            endpoint,
            current: None,
        }
    }

    pub const fn endpoint(&self) -> BoardEndpoint {
        self.endpoint
    }

    pub fn post(&mut self, packet: BoardPacket) {
        self.current = Some(packet);
    }

    pub fn read(&self) -> Option<BoardPacket> {
        self.current.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolPayload(Vec<u8>);

impl ProtocolPayload {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub trait BoardTransport {
    type Error;

    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<(), Self::Error>;

    fn read(&mut self, endpoint: BoardEndpoint) -> Result<Option<BoardPacket>, Self::Error>;
}

pub type BoardPostFuture<'a, Error> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>>;

pub type BoardReadFuture<'a, Error> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Option<BoardPacket>, Error>> + Send + 'a>,
>;

pub trait AsyncBoardTransport {
    type Error;

    fn post<'a>(
        &'a mut self,
        endpoint: BoardEndpoint,
        packet: BoardPacket,
    ) -> BoardPostFuture<'a, Self::Error>;

    fn read<'a>(&'a mut self, endpoint: BoardEndpoint) -> BoardReadFuture<'a, Self::Error>;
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

pub trait Reconstructor {
    type Output;
    type Error;

    fn accept(
        &mut self,
        endpoint: BoardEndpoint,
        payload: ProtocolPayload,
    ) -> Result<(), Self::Error>;

    fn finish(self) -> Result<Self::Output, Self::Error>;
}

#[derive(Debug)]
pub enum BoardError<TransportError, CodecError, ReconstructionError> {
    Transport(TransportError),
    Codec(CodecError),
    Reconstruction(ReconstructionError),
}

pub type BoardReadResult<TransportError, CodecError, ReconstructionError, Output> =
    Result<ReadReport<Output>, BoardError<TransportError, CodecError, ReconstructionError>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostReport {
    attempted: usize,
}

impl PostReport {
    pub const fn attempted(self) -> usize {
        self.attempted
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReadReport<Output> {
    reads: usize,
    decode_attempts: usize,
    reconstructed: Output,
}

impl<Output> ReadReport<Output> {
    pub const fn reads(&self) -> usize {
        self.reads
    }

    pub const fn decode_attempts(&self) -> usize {
        self.decode_attempts
    }

    pub const fn reconstructed(&self) -> &Output {
        &self.reconstructed
    }
}

pub fn post_all<T, C>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: BoardTransport,
    C: PacketCodec,
{
    post_all_in_order(transport, codec, &profile.order(), payload)
}

pub fn read_all<T, C, R>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: BoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    read_all_in_order(transport, codec, &profile.order(), reconstructor)
}

pub fn post_all_in_order<T, C>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: BoardTransport,
    C: PacketCodec,
{
    let mut attempted = 0;
    for &endpoint in order.endpoints() {
        let packet = codec.encode(endpoint, payload).map_err(BoardError::Codec)?;
        transport
            .post(endpoint, packet)
            .map_err(BoardError::Transport)?;
        attempted += 1;
    }

    Ok(PostReport { attempted })
}

pub fn read_all_in_order<T, C, R>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    mut reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: BoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    let mut reads = 0;
    let mut decode_attempts = 0;

    for &endpoint in order.endpoints() {
        reads += 1;
        let packet = transport.read(endpoint).map_err(BoardError::Transport)?;
        let Some(packet) = packet else {
            continue;
        };

        decode_attempts += 1;
        let payload = codec.decode(endpoint, &packet).map_err(BoardError::Codec)?;
        let Some(payload) = payload else {
            continue;
        };

        reconstructor
            .accept(endpoint, payload)
            .map_err(BoardError::Reconstruction)?;
    }

    let reconstructed = reconstructor.finish().map_err(BoardError::Reconstruction)?;
    Ok(ReadReport {
        reads,
        decode_attempts,
        reconstructed,
    })
}

pub async fn post_all_async<T, C>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
{
    post_all_async_in_order(transport, codec, &profile.order(), payload).await
}

pub async fn post_all_async_in_order<T, C>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
{
    let mut attempted = 0;
    for &endpoint in order.endpoints() {
        let packet = codec.encode(endpoint, payload).map_err(BoardError::Codec)?;
        transport
            .post(endpoint, packet)
            .await
            .map_err(BoardError::Transport)?;
        attempted += 1;
    }

    Ok(PostReport { attempted })
}

pub async fn read_all_async<T, C, R>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    read_all_async_in_order(transport, codec, &profile.order(), reconstructor).await
}

pub async fn read_all_async_in_order<T, C, R>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    mut reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    let mut reads = 0;
    let mut decode_attempts = 0;

    for &endpoint in order.endpoints() {
        reads += 1;
        let packet = transport
            .read(endpoint)
            .await
            .map_err(BoardError::Transport)?;
        let Some(packet) = packet else {
            continue;
        };

        decode_attempts += 1;
        let payload = codec.decode(endpoint, &packet).map_err(BoardError::Codec)?;
        let Some(payload) = payload else {
            continue;
        };

        reconstructor
            .accept(endpoint, payload)
            .map_err(BoardError::Reconstruction)?;
    }

    let reconstructed = reconstructor.finish().map_err(BoardError::Reconstruction)?;
    Ok(ReadReport {
        reads,
        decode_attempts,
        reconstructed,
    })
}
