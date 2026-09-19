use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use ed25519_dalek::{Signer as Ed25519Signer, SigningKey as Ed25519SigningKey, VerifyingKey};
use p256::{
    ecdsa::{Signature, SigningKey as P256SigningKey, VerifyingKey as P256VerifyingKey},
    pkcs8::{DecodePrivateKey, EncodePrivateKey},
};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};
use x509_parser::parse_x509_certificate;

use super::{
    clock::{ClockError, ClockSample, LocalClock, UnavailableClock},
    names::{CanonicalName, CanonicalNameError},
    proof::{exporter_bound_proof, ProofError},
};
use crate::board::MAX_QUORUM_WIDTH as BOARD_MAX_QUORUM_WIDTH;

pub const IDENTITY_CERTIFICATE_DIGEST_LENGTH: usize = 32;
pub const CHANNEL_SECRET_LENGTH: usize = 32;
pub const DISCOVERY_PUBLIC_KEY_LENGTH: usize = 32;
// authentication.md §Provisioned profile and §Lifecycle policy define the quorum bound and local duration/resource limits.
pub const MAX_QUORUM_WIDTH: u8 = BOARD_MAX_QUORUM_WIDTH as u8;
pub const MAX_PROFILE_DURATION_SECONDS: u64 = 31_536_000;
pub const MAX_RESOURCE_CAP: u32 = 1_000_000;

type ActiveSnapshotToken = Arc<AtomicBool>;

pub fn identity_certificate_digest(der: &[u8]) -> [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH] {
    let digest = Sha256::digest(der);
    let mut output = [0u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH];
    output.copy_from_slice(&digest);
    output
}

// authentication.md §Certificate profile restricts certificates to P-256 and ECDSA-SHA256.
const EC_PUBLIC_KEY_OID: &str = "1.2.840.10045.2.1";
const P256_CURVE_OID: &str = "1.2.840.10045.3.1.7";
const ECDSA_SHA256_OID: &str = "1.2.840.10045.4.3.2";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMaterialError {
    InvalidPkcs8,
    InvalidRawKeyLength { actual: usize },
    InvalidRawKey,
}

impl fmt::Display for KeyMaterialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPkcs8 => formatter.write_str("invalid P-256 PKCS#8 private key"),
            Self::InvalidRawKeyLength { actual } => {
                write!(
                    formatter,
                    "raw P-256 private key has {actual} bytes; expected 32"
                )
            }
            Self::InvalidRawKey => formatter.write_str("invalid raw P-256 private key"),
        }
    }
}

impl std::error::Error for KeyMaterialError {}

#[derive(Clone)]
pub struct IdentitySigningKey {
    key: P256SigningKey,
}

impl IdentitySigningKey {
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, KeyMaterialError> {
        P256SigningKey::from_pkcs8_der(der)
            .map(|key| Self { key })
            .map_err(|_| KeyMaterialError::InvalidPkcs8)
    }

    pub fn from_raw_bytes(bytes: &[u8]) -> Result<Self, KeyMaterialError> {
        if bytes.len() != 32 {
            return Err(KeyMaterialError::InvalidRawKeyLength {
                actual: bytes.len(),
            });
        }
        P256SigningKey::from_slice(bytes)
            .map(|key| Self { key })
            .map_err(|_| KeyMaterialError::InvalidRawKey)
    }

    pub fn signing_capability(&self) -> IdentitySigningCapability<'_> {
        IdentitySigningCapability { key: &self.key }
    }

    pub fn verifying_key(&self) -> P256VerifyingKey {
        *self.key.verifying_key()
    }
}

impl From<P256SigningKey> for IdentitySigningKey {
    fn from(key: P256SigningKey) -> Self {
        Self { key }
    }
}

impl fmt::Debug for IdentitySigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("IdentitySigningKey(<redacted>)")
    }
}

pub struct IdentitySigningCapability<'a> {
    key: &'a P256SigningKey,
}

impl IdentitySigningCapability<'_> {
    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        let signature: Signature = self.key.sign(message);
        signature.to_der().as_bytes().to_vec()
    }

    pub fn pkcs8_der(&self) -> Result<Vec<u8>, KeyMaterialError> {
        self.key
            .to_pkcs8_der()
            .map(|document| document.as_bytes().to_vec())
            .map_err(|_| KeyMaterialError::InvalidPkcs8)
    }

    pub fn verifying_key(&self) -> P256VerifyingKey {
        *self.key.verifying_key()
    }
}

impl fmt::Debug for IdentitySigningCapability<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("IdentitySigningCapability(<redacted>)")
    }
}

#[derive(Clone)]
pub struct DiscoveryDecryptionKey {
    key: StaticSecret,
}

impl DiscoveryDecryptionKey {
    pub fn from_bytes(bytes: [u8; DISCOVERY_PUBLIC_KEY_LENGTH]) -> Self {
        Self {
            key: StaticSecret::from(bytes),
        }
    }

    pub fn public_key(&self) -> [u8; DISCOVERY_PUBLIC_KEY_LENGTH] {
        X25519PublicKey::from(&self.key).to_bytes()
    }

    pub fn capability(&self) -> DiscoveryDecryptionCapability<'_> {
        DiscoveryDecryptionCapability { key: &self.key }
    }
}

impl From<[u8; DISCOVERY_PUBLIC_KEY_LENGTH]> for DiscoveryDecryptionKey {
    fn from(bytes: [u8; DISCOVERY_PUBLIC_KEY_LENGTH]) -> Self {
        Self::from_bytes(bytes)
    }
}

impl fmt::Debug for DiscoveryDecryptionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DiscoveryDecryptionKey(<redacted>)")
    }
}

pub struct DiscoveryDecryptionCapability<'a> {
    key: &'a StaticSecret,
}

impl DiscoveryDecryptionCapability<'_> {
    pub(crate) fn private_key_bytes(&self) -> [u8; 32] {
        self.key.to_bytes()
    }

    pub fn public_key(&self) -> [u8; DISCOVERY_PUBLIC_KEY_LENGTH] {
        X25519PublicKey::from(self.key).to_bytes()
    }

    pub fn diffie_hellman(
        &self,
        peer_public_key: &[u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    ) -> Result<[u8; DISCOVERY_PUBLIC_KEY_LENGTH], CapabilityError> {
        let shared = self
            .key
            .diffie_hellman(&X25519PublicKey::from(*peer_public_key));
        if shared.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(CapabilityError::InvalidKeyAgreement);
        }
        Ok(*shared.as_bytes())
    }
}

impl fmt::Debug for DiscoveryDecryptionCapability<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DiscoveryDecryptionCapability(<redacted>)")
    }
}

#[derive(Clone)]
pub struct DiscoverySigningKey {
    key: Ed25519SigningKey,
}

impl DiscoverySigningKey {
    pub fn from_bytes(bytes: [u8; DISCOVERY_PUBLIC_KEY_LENGTH]) -> Self {
        Self {
            key: Ed25519SigningKey::from_bytes(&bytes),
        }
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }

    pub fn capability(&self) -> DiscoverySigningCapability<'_> {
        DiscoverySigningCapability { key: &self.key }
    }
}

impl From<[u8; DISCOVERY_PUBLIC_KEY_LENGTH]> for DiscoverySigningKey {
    fn from(bytes: [u8; DISCOVERY_PUBLIC_KEY_LENGTH]) -> Self {
        Self::from_bytes(bytes)
    }
}

impl fmt::Debug for DiscoverySigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DiscoverySigningKey(<redacted>)")
    }
}

pub struct DiscoverySigningCapability<'a> {
    key: &'a Ed25519SigningKey,
}

impl DiscoverySigningCapability<'_> {
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.key.sign(message).to_bytes()
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }
}

impl fmt::Debug for DiscoverySigningCapability<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DiscoverySigningCapability(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityError {
    InvalidKeyAgreement,
    InvalidStage(ProofError),
}

impl fmt::Display for CapabilityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKeyAgreement => formatter.write_str("X25519 produced an all-zero secret"),
            Self::InvalidStage(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for CapabilityError {}

pub struct ChannelMacCapability<'a> {
    key: &'a [u8; CHANNEL_SECRET_LENGTH],
}

impl ChannelMacCapability<'_> {
    pub fn proof(
        &self,
        exporter: &[u8; 32],
        context: &[u8],
        stage: u8,
        fields: &[u8],
    ) -> Result<[u8; 32], ProofError> {
        exporter_bound_proof(*self.key, *exporter, context, stage, fields)
    }
}

impl fmt::Debug for ChannelMacCapability<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChannelMacCapability(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelGrantError {
    EmptyId,
    EmptyDomain,
    TextTooLong { field: &'static str, actual: usize },
    InvalidQuorumWidth { actual: u8 },
}

impl fmt::Display for ChannelGrantError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyId => formatter.write_str("channel grant id is empty"),
            Self::EmptyDomain => formatter.write_str("channel grant domain is empty"),
            Self::TextTooLong { field, actual } => {
                write!(
                    formatter,
                    "channel grant {field} has {actual} bytes; maximum is 255"
                )
            }
            Self::InvalidQuorumWidth { actual } => {
                write!(
                    formatter,
                    "channel grant quorum width {actual} is outside 1..={BOARD_MAX_QUORUM_WIDTH}"
                )
            }
        }
    }
}

impl std::error::Error for ChannelGrantError {}

#[derive(Clone, PartialEq, Eq)]
pub struct ChannelGrant {
    channel_id: String,
    domain: String,
    secret: [u8; CHANNEL_SECRET_LENGTH],
    quorum_width: u8,
    identity_pair: OrderedIdentityPair,
}

impl ChannelGrant {
    pub fn new(
        channel_id: impl Into<String>,
        domain: impl Into<String>,
        secret: [u8; CHANNEL_SECRET_LENGTH],
        quorum_width: u8,
        operator_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
        endpoint_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    ) -> Result<Self, ChannelGrantError> {
        let channel_id = channel_id.into();
        let domain = domain.into();
        validate_channel_text(&channel_id, "id", true)?;
        validate_channel_text(&domain, "domain", false)?;
        if !(1..=BOARD_MAX_QUORUM_WIDTH).contains(&usize::from(quorum_width)) {
            return Err(ChannelGrantError::InvalidQuorumWidth {
                actual: quorum_width,
            });
        }
        Ok(Self {
            channel_id,
            domain,
            secret,
            quorum_width,
            identity_pair: OrderedIdentityPair {
                operator: operator_identity_digest,
                endpoint: endpoint_identity_digest,
            },
        })
    }

    pub fn channel_id(&self) -> &str {
        &self.channel_id
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    pub const fn quorum_width(&self) -> u8 {
        self.quorum_width
    }

    pub const fn identity_pair(&self) -> OrderedIdentityPair {
        self.identity_pair
    }

    pub const fn operator_identity_digest(&self) -> &[u8; 32] {
        &self.identity_pair.operator
    }

    pub const fn endpoint_identity_digest(&self) -> &[u8; 32] {
        &self.identity_pair.endpoint
    }

    pub fn mac_capability(&self) -> ChannelMacCapability<'_> {
        ChannelMacCapability { key: &self.secret }
    }

    pub(crate) const fn secret_bytes(&self) -> &[u8; CHANNEL_SECRET_LENGTH] {
        &self.secret
    }

    fn selector(&self) -> GrantSelector {
        GrantSelector {
            channel_id: self.channel_id.clone(),
            domain: self.domain.clone(),
            identity_pair: self.identity_pair,
        }
    }

    pub fn selector_for_policy(&self) -> GrantSelector {
        self.selector()
    }
}

impl fmt::Debug for ChannelGrant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChannelGrant")
            .field("channel_id", &self.channel_id)
            .field("domain", &self.domain)
            .field("secret", &"<redacted>")
            .field("quorum_width", &self.quorum_width)
            .field("identity_pair", &self.identity_pair)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrderedIdentityPair {
    operator: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    endpoint: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
}

impl OrderedIdentityPair {
    pub const fn new(
        operator: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
        endpoint: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    ) -> Self {
        Self { operator, endpoint }
    }

    pub const fn operator(self) -> [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH] {
        self.operator
    }

    pub const fn endpoint(self) -> [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH] {
        self.endpoint
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GrantSelector {
    channel_id: String,
    domain: String,
    identity_pair: OrderedIdentityPair,
}

impl GrantSelector {
    pub fn from_grant(grant: &ChannelGrant) -> Self {
        grant.selector()
    }

    pub fn new(
        channel_id: impl Into<String>,
        domain: impl Into<String>,
        operator_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
        endpoint_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    ) -> Result<Self, ChannelGrantError> {
        let grant = ChannelGrant::new(
            channel_id,
            domain,
            [0u8; CHANNEL_SECRET_LENGTH],
            1,
            operator_identity_digest,
            endpoint_identity_digest,
        )?;
        Ok(grant.selector())
    }

    pub fn channel_id(&self) -> &str {
        &self.channel_id
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    pub const fn identity_pair(&self) -> OrderedIdentityPair {
        self.identity_pair
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyRecordError {
    Name(CanonicalNameError),
    Grant(ChannelGrantError),
    InvalidPublicKey,
    ZeroPublicKey,
}

impl fmt::Display for PolicyRecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(error) => error.fmt(formatter),
            Self::Grant(error) => error.fmt(formatter),
            Self::InvalidPublicKey => formatter.write_str("invalid policy public key"),
            Self::ZeroPublicKey => formatter.write_str("policy X25519 public key is all zero"),
        }
    }
}

impl std::error::Error for PolicyRecordError {}

#[derive(Clone, PartialEq, Eq)]
pub struct PeerPolicy {
    server_name: CanonicalName,
    endpoint_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    discovery_encryption_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    discovery_verification_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    permitted_grants: Vec<GrantSelector>,
}

impl PeerPolicy {
    pub fn new(
        server_name: impl AsRef<str>,
        endpoint_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
        discovery_encryption_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
        discovery_verification_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
        permitted_grants: Vec<GrantSelector>,
    ) -> Result<Self, PolicyRecordError> {
        if discovery_encryption_key.iter().all(|byte| *byte == 0) {
            return Err(PolicyRecordError::ZeroPublicKey);
        }
        VerifyingKey::from_bytes(&discovery_verification_key)
            .map_err(|_| PolicyRecordError::InvalidPublicKey)?;
        Ok(Self {
            server_name: CanonicalName::parse(server_name.as_ref())
                .map_err(PolicyRecordError::Name)?,
            endpoint_identity_digest,
            discovery_encryption_key,
            discovery_verification_key,
            permitted_grants,
        })
    }

    pub fn server_name(&self) -> &CanonicalName {
        &self.server_name
    }

    pub const fn endpoint_identity_digest(&self) -> &[u8; 32] {
        &self.endpoint_identity_digest
    }

    pub const fn discovery_encryption_key(&self) -> &[u8; 32] {
        &self.discovery_encryption_key
    }

    pub const fn discovery_verification_key(&self) -> &[u8; 32] {
        &self.discovery_verification_key
    }

    pub fn permitted_grants(&self) -> &[GrantSelector] {
        &self.permitted_grants
    }
}

impl fmt::Debug for PeerPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerPolicy")
            .field("server_name", &self.server_name)
            .field("endpoint_identity_digest", &self.endpoint_identity_digest)
            .field("discovery_encryption_key", &"<public>")
            .field("discovery_verification_key", &"<public>")
            .field("permitted_grants", &self.permitted_grants)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OperatorPolicy {
    identity_certificate_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    canonical_name: CanonicalName,
    discovery_encryption_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    discovery_verification_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    permitted_grants: Vec<GrantSelector>,
}

impl OperatorPolicy {
    pub fn new(
        identity_certificate_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
        canonical_name: impl AsRef<str>,
        discovery_encryption_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
        discovery_verification_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
        permitted_grants: Vec<GrantSelector>,
    ) -> Result<Self, PolicyRecordError> {
        if discovery_encryption_key.iter().all(|byte| *byte == 0) {
            return Err(PolicyRecordError::ZeroPublicKey);
        }
        VerifyingKey::from_bytes(&discovery_verification_key)
            .map_err(|_| PolicyRecordError::InvalidPublicKey)?;
        Ok(Self {
            identity_certificate_digest,
            canonical_name: CanonicalName::parse(canonical_name.as_ref())
                .map_err(PolicyRecordError::Name)?,
            discovery_encryption_key,
            discovery_verification_key,
            permitted_grants,
        })
    }

    pub const fn identity_certificate_digest(&self) -> &[u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH] {
        &self.identity_certificate_digest
    }

    pub fn canonical_name(&self) -> &CanonicalName {
        &self.canonical_name
    }

    pub const fn discovery_encryption_key(&self) -> &[u8; 32] {
        &self.discovery_encryption_key
    }

    pub const fn discovery_verification_key(&self) -> &[u8; 32] {
        &self.discovery_verification_key
    }

    pub fn permitted_grants(&self) -> &[GrantSelector] {
        &self.permitted_grants
    }
}

impl fmt::Debug for OperatorPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OperatorPolicy")
            .field(
                "identity_certificate_digest",
                &self.identity_certificate_digest,
            )
            .field("canonical_name", &self.canonical_name)
            .field("discovery_encryption_key", &"<public>")
            .field("discovery_verification_key", &"<public>")
            .field("permitted_grants", &self.permitted_grants)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterError {
    Zero { field: &'static str },
    OutOfRange { field: &'static str, maximum: u64 },
}

impl fmt::Display for ParameterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero { field } => write!(formatter, "{field} must be positive"),
            Self::OutOfRange { field, maximum } => {
                write!(formatter, "{field} exceeds local limit {maximum}")
            }
        }
    }
}

impl std::error::Error for ParameterError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleParameters {
    leaf_lifetime_seconds: u64,
    max_peer_leaf_span_seconds: u64,
    publication_lifetime_seconds: u64,
    handshake_budget_seconds: u64,
    max_connection_seconds: u64,
    clock_skew_seconds: u64,
    max_concurrent_handshakes: u32,
    max_active_publications: u32,
    max_buffered_discovery_candidates: u32,
    max_pending_verifications: u32,
}

impl LifecycleParameters {
    #[expect(
        clippy::too_many_arguments,
        reason = "constructor mirrors the fixed lifecycle parameter set"
    )]
    pub fn new(
        leaf_lifetime_seconds: u64,
        max_peer_leaf_span_seconds: u64,
        publication_lifetime_seconds: u64,
        handshake_budget_seconds: u64,
        max_connection_seconds: u64,
        clock_skew_seconds: u64,
        max_concurrent_handshakes: u32,
        max_active_publications: u32,
        max_buffered_discovery_candidates: u32,
        max_pending_verifications: u32,
    ) -> Result<Self, ParameterError> {
        let parameters = Self {
            leaf_lifetime_seconds,
            max_peer_leaf_span_seconds,
            publication_lifetime_seconds,
            handshake_budget_seconds,
            max_connection_seconds,
            clock_skew_seconds,
            max_concurrent_handshakes,
            max_active_publications,
            max_buffered_discovery_candidates,
            max_pending_verifications,
        };
        parameters.validate()?;
        Ok(parameters)
    }

    pub fn validate(&self) -> Result<(), ParameterError> {
        for (field, value) in [
            ("leaf_lifetime_seconds", self.leaf_lifetime_seconds),
            (
                "max_peer_leaf_span_seconds",
                self.max_peer_leaf_span_seconds,
            ),
            (
                "publication_lifetime_seconds",
                self.publication_lifetime_seconds,
            ),
            ("handshake_budget_seconds", self.handshake_budget_seconds),
            ("max_connection_seconds", self.max_connection_seconds),
        ] {
            if value == 0 {
                return Err(ParameterError::Zero { field });
            }
            if value > MAX_PROFILE_DURATION_SECONDS {
                return Err(ParameterError::OutOfRange {
                    field,
                    maximum: MAX_PROFILE_DURATION_SECONDS,
                });
            }
        }
        if self.clock_skew_seconds > MAX_PROFILE_DURATION_SECONDS {
            return Err(ParameterError::OutOfRange {
                field: "clock_skew_seconds",
                maximum: MAX_PROFILE_DURATION_SECONDS,
            });
        }
        for (field, value) in [
            ("max_concurrent_handshakes", self.max_concurrent_handshakes),
            ("max_active_publications", self.max_active_publications),
            (
                "max_buffered_discovery_candidates",
                self.max_buffered_discovery_candidates,
            ),
            ("max_pending_verifications", self.max_pending_verifications),
        ] {
            if value == 0 {
                return Err(ParameterError::Zero { field });
            }
            if value > MAX_RESOURCE_CAP {
                return Err(ParameterError::OutOfRange {
                    field,
                    maximum: u64::from(MAX_RESOURCE_CAP),
                });
            }
        }
        Ok(())
    }

    pub const fn leaf_lifetime_seconds(&self) -> u64 {
        self.leaf_lifetime_seconds
    }

    pub const fn max_peer_leaf_span_seconds(&self) -> u64 {
        self.max_peer_leaf_span_seconds
    }

    pub const fn publication_lifetime_seconds(&self) -> u64 {
        self.publication_lifetime_seconds
    }

    pub const fn handshake_budget_seconds(&self) -> u64 {
        self.handshake_budget_seconds
    }

    pub const fn max_connection_seconds(&self) -> u64 {
        self.max_connection_seconds
    }

    pub const fn clock_skew_seconds(&self) -> u64 {
        self.clock_skew_seconds
    }

    pub const fn max_concurrent_handshakes(&self) -> u32 {
        self.max_concurrent_handshakes
    }

    pub const fn max_active_publications(&self) -> u32 {
        self.max_active_publications
    }

    pub const fn max_buffered_discovery_candidates(&self) -> u32 {
        self.max_buffered_discovery_candidates
    }

    pub const fn max_pending_verifications(&self) -> u32 {
        self.max_pending_verifications
    }
}

impl Default for LifecycleParameters {
    fn default() -> Self {
        Self::new(3_600, 86_400, 3_600, 30, 3_600, 30, 64, 64, 4_096, 256)
            .expect("default lifecycle parameters are valid")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidTrustProfile {
    MissingField(&'static str),
    NonCanonicalName(CanonicalNameError),
    InvalidCertificate,
    IdentityCertificateConstraints,
    RootCertificateConstraints,
    RootDoesNotSignIdentity,
    KeyCertificateMismatch,
    DiscoveryKeyMismatch,
    UnsupportedCrypto,
    InvalidKeyMaterial(KeyMaterialError),
    InvalidPolicy(PolicyRecordError),
    DuplicateServerName,
    DuplicateOperatorIdentity,
    DuplicateGrant,
    AmbiguousIdentityMapping,
    InvalidRelationship,
    BadParameters(ParameterError),
}

impl fmt::Display for InvalidTrustProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField(field) => write!(formatter, "trust profile is missing {field}"),
            Self::NonCanonicalName(error) => error.fmt(formatter),
            Self::InvalidCertificate => formatter.write_str("invalid X.509 certificate DER"),
            Self::IdentityCertificateConstraints => {
                formatter.write_str("identity certificate is not a CA pathLen=0 signer")
            }
            Self::RootCertificateConstraints => {
                formatter.write_str("root certificate is not a CA trust anchor")
            }
            Self::RootDoesNotSignIdentity => {
                formatter.write_str("root certificate does not sign the identity certificate")
            }
            Self::KeyCertificateMismatch => {
                formatter.write_str("identity signing key does not match its certificate")
            }
            Self::DiscoveryKeyMismatch => {
                formatter.write_str("discovery key does not match its expected public key")
            }
            Self::UnsupportedCrypto => formatter.write_str("profile uses unsupported cryptography"),
            Self::InvalidKeyMaterial(error) => error.fmt(formatter),
            Self::InvalidPolicy(error) => error.fmt(formatter),
            Self::DuplicateServerName => formatter.write_str("duplicate peer server_name mapping"),
            Self::DuplicateOperatorIdentity => {
                formatter.write_str("duplicate operator identity mapping")
            }
            Self::DuplicateGrant => formatter.write_str("duplicate channel grant mapping"),
            Self::AmbiguousIdentityMapping => formatter.write_str("ambiguous identity mapping"),
            Self::InvalidRelationship => formatter.write_str("grant relationship is not permitted"),
            Self::BadParameters(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for InvalidTrustProfile {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustLookupError {
    InvalidName(CanonicalNameError),
    InvalidDigestLength { actual: usize },
    PeerNotFound { server_name: String },
    PeerIdentityNotFound,
    PeerAmbiguous { server_name: String },
    OperatorNotFound { digest: [u8; 32] },
    OperatorAmbiguous { digest: [u8; 32] },
    GrantNotFound,
    GrantAmbiguous,
}

impl fmt::Display for TrustLookupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(error) => error.fmt(formatter),
            Self::InvalidDigestLength { actual } => {
                write!(formatter, "identity digest has {actual} bytes; expected 32")
            }
            Self::PeerNotFound { server_name } => {
                write!(formatter, "no peer policy for {server_name}")
            }
            Self::PeerIdentityNotFound => {
                formatter.write_str("no peer policy for the endpoint identity")
            }
            Self::PeerAmbiguous { server_name } => {
                write!(formatter, "ambiguous peer policy for {server_name}")
            }
            Self::OperatorNotFound { .. } => {
                formatter.write_str("operator identity is not authorized")
            }
            Self::OperatorAmbiguous { .. } => {
                formatter.write_str("operator identity mapping is ambiguous")
            }
            Self::GrantNotFound => formatter.write_str("channel grant is not authorized"),
            Self::GrantAmbiguous => formatter.write_str("channel grant mapping is ambiguous"),
        }
    }
}

impl std::error::Error for TrustLookupError {}

pub struct PortalTrustProfileBuilder {
    root_certificate_der: Option<Vec<u8>>,
    identity_certificate_der: Option<Vec<u8>>,
    identity_signing_key: Option<IdentitySigningKey>,
    local_name: Option<String>,
    discovery_private_key: Option<DiscoveryDecryptionKey>,
    discovery_signing_key: Option<DiscoverySigningKey>,
    expected_discovery_encryption_key: Option<[u8; 32]>,
    expected_discovery_verification_key: Option<[u8; 32]>,
    peer_policies: Vec<PeerPolicy>,
    operator_policies: Vec<OperatorPolicy>,
    channel_grants: Vec<ChannelGrant>,
    parameters: LifecycleParameters,
    clock: Arc<dyn LocalClock>,
}

impl Default for PortalTrustProfileBuilder {
    fn default() -> Self {
        Self {
            root_certificate_der: None,
            identity_certificate_der: None,
            identity_signing_key: None,
            local_name: None,
            discovery_private_key: None,
            discovery_signing_key: None,
            expected_discovery_encryption_key: None,
            expected_discovery_verification_key: None,
            peer_policies: Vec::new(),
            operator_policies: Vec::new(),
            channel_grants: Vec::new(),
            parameters: LifecycleParameters::default(),
            clock: Arc::new(UnavailableClock),
        }
    }
}

impl PortalTrustProfileBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn root_certificate_der(mut self, der: impl Into<Vec<u8>>) -> Self {
        self.root_certificate_der = Some(der.into());
        self
    }

    pub fn identity_certificate_der(mut self, der: impl Into<Vec<u8>>) -> Self {
        self.identity_certificate_der = Some(der.into());
        self
    }

    pub fn identity_signing_key(mut self, key: impl Into<IdentitySigningKey>) -> Self {
        self.identity_signing_key = Some(key.into());
        self
    }

    pub fn identity_signing_key_pkcs8_der(mut self, der: &[u8]) -> Result<Self, KeyMaterialError> {
        self.identity_signing_key = Some(IdentitySigningKey::from_pkcs8_der(der)?);
        Ok(self)
    }

    pub fn local_name(mut self, name: impl Into<String>) -> Self {
        self.local_name = Some(name.into());
        self
    }

    pub fn discovery_private_key(mut self, key: impl Into<DiscoveryDecryptionKey>) -> Self {
        self.discovery_private_key = Some(key.into());
        self
    }

    pub fn discovery_signing_key(mut self, key: impl Into<DiscoverySigningKey>) -> Self {
        self.discovery_signing_key = Some(key.into());
        self
    }

    pub fn expected_discovery_encryption_key(mut self, key: [u8; 32]) -> Self {
        self.expected_discovery_encryption_key = Some(key);
        self
    }

    pub fn expected_discovery_verification_key(mut self, key: [u8; 32]) -> Self {
        self.expected_discovery_verification_key = Some(key);
        self
    }

    pub fn peer_policy(mut self, policy: PeerPolicy) -> Self {
        self.peer_policies.push(policy);
        self
    }

    pub fn operator_policy(mut self, policy: OperatorPolicy) -> Self {
        self.operator_policies.push(policy);
        self
    }

    pub fn channel_grant(mut self, grant: ChannelGrant) -> Self {
        self.channel_grants.push(grant);
        self
    }

    pub fn parameters(mut self, parameters: LifecycleParameters) -> Self {
        self.parameters = parameters;
        self
    }

    pub fn clock(mut self, clock: Arc<dyn LocalClock>) -> Self {
        self.clock = clock;
        self
    }

    pub fn build(self) -> Result<Arc<PortalTrustProfile>, InvalidTrustProfile> {
        PortalTrustProfile::from_builder(self)
    }
}

pub struct PortalTrustProfile {
    root_certificate_der: Arc<[u8]>,
    identity_certificate_der: Arc<[u8]>,
    identity_certificate_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    identity_signing_key: IdentitySigningKey,
    local_name: CanonicalName,
    discovery_private_key: DiscoveryDecryptionKey,
    discovery_signing_key: DiscoverySigningKey,
    peer_policies: BTreeMap<CanonicalName, PeerPolicy>,
    operator_policies: BTreeMap<[u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH], OperatorPolicy>,
    channel_grants: Vec<ChannelGrant>,
    parameters: LifecycleParameters,
    clock: Arc<dyn LocalClock>,
    active_snapshot: ActiveSnapshotToken,
}

impl PortalTrustProfile {
    pub fn builder() -> PortalTrustProfileBuilder {
        PortalTrustProfileBuilder::new()
    }

    pub fn new(builder: PortalTrustProfileBuilder) -> Result<Arc<Self>, InvalidTrustProfile> {
        Self::from_builder(builder)
    }

    fn from_builder(builder: PortalTrustProfileBuilder) -> Result<Arc<Self>, InvalidTrustProfile> {
        builder
            .parameters
            .validate()
            .map_err(InvalidTrustProfile::BadParameters)?;
        let local_name = CanonicalName::parse(
            builder
                .local_name
                .as_deref()
                .ok_or(InvalidTrustProfile::MissingField("local_name"))?,
        )
        .map_err(InvalidTrustProfile::NonCanonicalName)?;
        let root_certificate_der = builder
            .root_certificate_der
            .ok_or(InvalidTrustProfile::MissingField("root_certificate_der"))?;
        let identity_certificate_der =
            builder
                .identity_certificate_der
                .ok_or(InvalidTrustProfile::MissingField(
                    "identity_certificate_der",
                ))?;
        let identity_signing_key = builder
            .identity_signing_key
            .ok_or(InvalidTrustProfile::MissingField("identity_signing_key"))?;
        let discovery_private_key = builder
            .discovery_private_key
            .ok_or(InvalidTrustProfile::MissingField("discovery_private_key"))?;
        let discovery_signing_key = builder
            .discovery_signing_key
            .ok_or(InvalidTrustProfile::MissingField("discovery_signing_key"))?;

        let identity_certificate_digest = validate_identity_chain(
            &root_certificate_der,
            &identity_certificate_der,
            &identity_signing_key,
        )?;

        if builder
            .expected_discovery_encryption_key
            .is_some_and(|expected| expected != discovery_private_key.public_key())
        {
            return Err(InvalidTrustProfile::DiscoveryKeyMismatch);
        }
        if builder
            .expected_discovery_verification_key
            .is_some_and(|expected| expected != discovery_signing_key.verifying_key().to_bytes())
        {
            return Err(InvalidTrustProfile::DiscoveryKeyMismatch);
        }

        let mut peer_policies = BTreeMap::new();
        let mut endpoint_identity_names = BTreeMap::new();
        for peer in builder.peer_policies {
            if peer_policies
                .insert(peer.server_name.clone(), peer.clone())
                .is_some()
            {
                return Err(InvalidTrustProfile::DuplicateServerName);
            }
            if endpoint_identity_names
                .insert(*peer.endpoint_identity_digest(), peer.server_name.clone())
                .is_some()
            {
                return Err(InvalidTrustProfile::AmbiguousIdentityMapping);
            }
        }

        let mut operator_policies = BTreeMap::new();
        let mut operator_names = BTreeMap::new();
        for operator in builder.operator_policies {
            if operator_policies
                .insert(*operator.identity_certificate_digest(), operator.clone())
                .is_some()
            {
                return Err(InvalidTrustProfile::DuplicateOperatorIdentity);
            }
            if operator_names
                .insert(
                    operator.canonical_name.clone(),
                    *operator.identity_certificate_digest(),
                )
                .is_some()
            {
                return Err(InvalidTrustProfile::AmbiguousIdentityMapping);
            }
        }

        let mut seen_grants = BTreeMap::new();
        for grant in &builder.channel_grants {
            if seen_grants.insert(grant.selector(), ()).is_some() {
                return Err(InvalidTrustProfile::DuplicateGrant);
            }
            let endpoint = endpoint_identity_names
                .get(grant.endpoint_identity_digest())
                .ok_or(InvalidTrustProfile::InvalidRelationship)?;
            let operator = operator_policies
                .get(grant.operator_identity_digest())
                .ok_or(InvalidTrustProfile::InvalidRelationship)?;
            let selector = grant.selector();
            let peer = peer_policies
                .get(endpoint)
                .ok_or(InvalidTrustProfile::InvalidRelationship)?;
            if !peer.permitted_grants.contains(&selector) {
                return Err(InvalidTrustProfile::InvalidRelationship);
            }
            if !operator.permitted_grants.contains(&selector) {
                return Err(InvalidTrustProfile::InvalidRelationship);
            }
        }

        Ok(Arc::new(Self {
            root_certificate_der: Arc::from(root_certificate_der),
            identity_certificate_der: Arc::from(identity_certificate_der),
            identity_certificate_digest,
            identity_signing_key,
            local_name,
            discovery_private_key,
            discovery_signing_key,
            peer_policies,
            operator_policies,
            channel_grants: builder.channel_grants,
            parameters: builder.parameters,
            clock: builder.clock,
            active_snapshot: Arc::new(AtomicBool::new(true)),
        }))
    }

    pub(crate) fn active_snapshot_token(&self) -> ActiveSnapshotToken {
        self.active_snapshot.clone()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active_snapshot.load(Ordering::Acquire)
    }

    pub(crate) fn retire(&self) {
        self.active_snapshot.store(false, Ordering::Release);
    }

    pub fn root_trust_anchor(&self) -> &[u8] {
        &self.root_certificate_der
    }

    pub fn identity_certificate_der(&self) -> &[u8] {
        &self.identity_certificate_der
    }

    pub const fn identity_certificate_digest(&self) -> &[u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH] {
        &self.identity_certificate_digest
    }

    pub fn identity_signing_capability(&self) -> IdentitySigningCapability<'_> {
        self.identity_signing_key.signing_capability()
    }

    pub fn identity_signing_key_pkcs8_der(&self) -> Result<Vec<u8>, KeyMaterialError> {
        self.identity_signing_key.signing_capability().pkcs8_der()
    }

    pub fn local_name(&self) -> &CanonicalName {
        &self.local_name
    }

    pub fn discovery_decryption_capability(&self) -> DiscoveryDecryptionCapability<'_> {
        self.discovery_private_key.capability()
    }

    pub fn discovery_signing_capability(&self) -> DiscoverySigningCapability<'_> {
        self.discovery_signing_key.capability()
    }

    pub fn discovery_encryption_public_key(&self) -> [u8; 32] {
        self.discovery_private_key.public_key()
    }

    pub fn discovery_verification_public_key(&self) -> VerifyingKey {
        self.discovery_signing_key.verifying_key()
    }

    pub const fn parameters(&self) -> &LifecycleParameters {
        &self.parameters
    }

    pub fn clock_sample(&self) -> Result<ClockSample, ClockError> {
        let sample = self.clock.sample()?;
        if sample.is_trusted() {
            Ok(sample)
        } else {
            Err(ClockError::Untrusted)
        }
    }

    pub fn trusted_time(&self) -> Result<i64, ClockError> {
        Ok(self.clock_sample()?.unix_seconds())
    }

    pub fn peer_policy(&self, server_name: &str) -> Result<&PeerPolicy, TrustLookupError> {
        let name = CanonicalName::parse(server_name).map_err(TrustLookupError::InvalidName)?;
        self.peer_policy_by_name(&name)
    }

    pub fn peer_policy_by_name(
        &self,
        server_name: &CanonicalName,
    ) -> Result<&PeerPolicy, TrustLookupError> {
        self.peer_policies
            .get(server_name)
            .ok_or_else(|| TrustLookupError::PeerNotFound {
                server_name: server_name.as_str().to_owned(),
            })
    }

    pub fn peer_policy_by_identity_digest(
        &self,
        identity_certificate_digest: &[u8; 32],
    ) -> Result<&PeerPolicy, TrustLookupError> {
        self.peer_policies
            .values()
            .find(|policy| policy.endpoint_identity_digest() == identity_certificate_digest)
            .ok_or(TrustLookupError::PeerIdentityNotFound)
    }

    pub fn operator_policy(
        &self,
        identity_certificate_digest: &[u8],
    ) -> Result<&OperatorPolicy, TrustLookupError> {
        let digest: [u8; 32] = identity_certificate_digest.try_into().map_err(|_| {
            TrustLookupError::InvalidDigestLength {
                actual: identity_certificate_digest.len(),
            }
        })?;
        self.operator_policies
            .get(&digest)
            .ok_or(TrustLookupError::OperatorNotFound { digest })
    }

    pub fn select_channel_grant(
        &self,
        channel_id: &str,
        domain: &str,
        operator_identity_digest: &[u8],
        endpoint_identity_digest: &[u8],
    ) -> Result<&ChannelGrant, TrustLookupError> {
        let operator_identity_digest: [u8; 32] =
            operator_identity_digest.try_into().map_err(|_| {
                TrustLookupError::InvalidDigestLength {
                    actual: operator_identity_digest.len(),
                }
            })?;
        let endpoint_identity_digest: [u8; 32] =
            endpoint_identity_digest.try_into().map_err(|_| {
                TrustLookupError::InvalidDigestLength {
                    actual: endpoint_identity_digest.len(),
                }
            })?;
        let mut matches = self.channel_grants.iter().filter(|grant| {
            grant.channel_id == channel_id
                && grant.domain == domain
                && grant.identity_pair
                    == OrderedIdentityPair::new(operator_identity_digest, endpoint_identity_digest)
        });
        let first = matches.next().ok_or(TrustLookupError::GrantNotFound)?;
        if matches.next().is_some() {
            return Err(TrustLookupError::GrantAmbiguous);
        }
        Ok(first)
    }

    pub fn channel_grant_by_selector(
        &self,
        selector: &GrantSelector,
    ) -> Result<&ChannelGrant, TrustLookupError> {
        let mut matches = self
            .channel_grants
            .iter()
            .filter(|grant| grant.selector() == *selector);
        let first = matches.next().ok_or(TrustLookupError::GrantNotFound)?;
        if matches.next().is_some() {
            return Err(TrustLookupError::GrantAmbiguous);
        }
        Ok(first)
    }

    pub fn channel_grants(&self) -> &[ChannelGrant] {
        &self.channel_grants
    }
}

impl fmt::Debug for PortalTrustProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PortalTrustProfile")
            .field("root_trust_anchor", &"<certificate>")
            .field("identity_certificate_der", &"<certificate>")
            .field(
                "identity_certificate_digest",
                &self.identity_certificate_digest,
            )
            .field("identity_signing_key", &"<redacted>")
            .field("local_name", &self.local_name)
            .field("discovery_private_key", &"<redacted>")
            .field("discovery_signing_key", &"<redacted>")
            .field("peer_policy_count", &self.peer_policies.len())
            .field("operator_policy_count", &self.operator_policies.len())
            .field("channel_grant_count", &self.channel_grants.len())
            .field("parameters", &self.parameters)
            .finish()
    }
}

fn validate_identity_chain(
    root_der: &[u8],
    identity_der: &[u8],
    signing_key: &IdentitySigningKey,
) -> Result<[u8; 32], InvalidTrustProfile> {
    let root = parse_certificate(root_der)?;
    let identity = parse_certificate(identity_der)?;
    if !is_supported_certificate(&root) || !is_supported_certificate(&identity) {
        return Err(InvalidTrustProfile::UnsupportedCrypto);
    }

    let root_constraints = root
        .basic_constraints()
        .map_err(|_| InvalidTrustProfile::InvalidCertificate)?
        .ok_or(InvalidTrustProfile::RootCertificateConstraints)?;
    if !root_constraints.value.ca {
        return Err(InvalidTrustProfile::RootCertificateConstraints);
    }
    let identity_constraints = identity
        .basic_constraints()
        .map_err(|_| InvalidTrustProfile::InvalidCertificate)?
        .ok_or(InvalidTrustProfile::IdentityCertificateConstraints)?;
    if !identity_constraints.critical
        || !identity_constraints.value.ca
        || identity_constraints.value.path_len_constraint != Some(0)
    {
        return Err(InvalidTrustProfile::IdentityCertificateConstraints);
    }
    let identity_key_usage = identity
        .key_usage()
        .map_err(|_| InvalidTrustProfile::InvalidCertificate)?
        .ok_or(InvalidTrustProfile::IdentityCertificateConstraints)?;
    if !identity_key_usage.critical || !identity_key_usage.value.key_cert_sign() {
        return Err(InvalidTrustProfile::IdentityCertificateConstraints);
    }

    if root.subject().as_raw() != identity.issuer().as_raw()
        || root.verify_signature(None).is_err()
        || identity.verify_signature(Some(root.public_key())).is_err()
    {
        return Err(InvalidTrustProfile::RootDoesNotSignIdentity);
    }

    let certificate_key =
        P256VerifyingKey::from_sec1_bytes(&identity.public_key().subject_public_key.data)
            .map_err(|_| InvalidTrustProfile::UnsupportedCrypto)?;
    let signing_key_bytes = signing_key
        .verifying_key()
        .to_encoded_point(false)
        .as_bytes()
        .to_vec();
    if certificate_key.to_encoded_point(false).as_bytes() != signing_key_bytes {
        return Err(InvalidTrustProfile::KeyCertificateMismatch);
    }

    Ok(identity_certificate_digest(identity_der))
}

fn parse_certificate<'a>(
    der: &'a [u8],
) -> Result<x509_parser::certificate::X509Certificate<'a>, InvalidTrustProfile> {
    let (remaining, certificate) =
        parse_x509_certificate(der).map_err(|_| InvalidTrustProfile::InvalidCertificate)?;
    if !remaining.is_empty() {
        return Err(InvalidTrustProfile::InvalidCertificate);
    }
    Ok(certificate)
}

fn is_supported_certificate(certificate: &x509_parser::certificate::X509Certificate<'_>) -> bool {
    let public_key = certificate.public_key();
    let curve = public_key
        .algorithm
        .parameters
        .as_ref()
        .and_then(|parameters| parameters.as_oid().ok())
        .map(|oid| oid.to_id_string());
    public_key.algorithm.algorithm.to_id_string() == EC_PUBLIC_KEY_OID
        && curve.as_deref() == Some(P256_CURVE_OID)
        && certificate.signature_algorithm.algorithm.to_id_string() == ECDSA_SHA256_OID
}

fn validate_channel_text(
    value: &str,
    field: &'static str,
    id: bool,
) -> Result<(), ChannelGrantError> {
    if value.is_empty() {
        return Err(if id {
            ChannelGrantError::EmptyId
        } else {
            ChannelGrantError::EmptyDomain
        });
    }
    if value.len() > 255 {
        return Err(ChannelGrantError::TextTooLong {
            field,
            actual: value.len(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose,
    };

    use super::*;

    struct ChainFixture {
        root_der: Vec<u8>,
        identity_der: Vec<u8>,
        identity_key_der: Vec<u8>,
    }

    fn chain_fixture(identity_is_ca: bool) -> ChainFixture {
        let root_key = KeyPair::generate().expect("root key");
        let mut root_params = CertificateParams::new(Vec::<String>::new()).expect("root params");
        root_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let root = CertifiedIssuer::self_signed(root_params, root_key).expect("root certificate");

        let identity_key = KeyPair::generate().expect("identity key");
        let mut identity_params =
            CertificateParams::new(Vec::<String>::new()).expect("identity params");
        identity_params.is_ca = if identity_is_ca {
            IsCa::Ca(BasicConstraints::Constrained(0))
        } else {
            IsCa::NoCa
        };
        identity_params.key_usages = if identity_is_ca {
            vec![KeyUsagePurpose::KeyCertSign]
        } else {
            vec![KeyUsagePurpose::DigitalSignature]
        };
        let identity = identity_params
            .signed_by(&identity_key, &root)
            .expect("identity certificate");

        ChainFixture {
            root_der: root.der().to_vec(),
            identity_der: identity.der().to_vec(),
            identity_key_der: identity_key.serialize_der(),
        }
    }

    fn valid_builder(chain: &ChainFixture) -> PortalTrustProfileBuilder {
        let endpoint_digest = identity_certificate_digest(&chain.identity_der);
        let operator_digest = [0x22; 32];
        let peer_decryption = DiscoveryDecryptionKey::from_bytes([0x02; 32]);
        let peer_signing = DiscoverySigningKey::from_bytes([0x03; 32]);
        let operator_decryption = DiscoveryDecryptionKey::from_bytes([0x04; 32]);
        let operator_signing = DiscoverySigningKey::from_bytes([0x05; 32]);
        let grant = ChannelGrant::new(
            "audit",
            "portal.test",
            [0x11; 32],
            2,
            operator_digest,
            endpoint_digest,
        )
        .expect("grant");
        let selector = GrantSelector::from_grant(&grant);
        let peer = PeerPolicy::new(
            "endpoint.test",
            endpoint_digest,
            peer_decryption.public_key(),
            peer_signing.verifying_key().to_bytes(),
            vec![selector.clone()],
        )
        .expect("peer policy");
        let operator = OperatorPolicy::new(
            operator_digest,
            "operator.test",
            operator_decryption.public_key(),
            operator_signing.verifying_key().to_bytes(),
            vec![selector],
        )
        .expect("operator policy");

        PortalTrustProfile::builder()
            .root_certificate_der(chain.root_der.clone())
            .identity_certificate_der(chain.identity_der.clone())
            .identity_signing_key_pkcs8_der(&chain.identity_key_der)
            .expect("identity key")
            .local_name("local.test")
            .discovery_private_key([0x01; 32])
            .discovery_signing_key([0x06; 32])
            .expected_discovery_encryption_key(
                DiscoveryDecryptionKey::from_bytes([0x01; 32]).public_key(),
            )
            .expected_discovery_verification_key(
                DiscoverySigningKey::from_bytes([0x06; 32])
                    .verifying_key()
                    .to_bytes(),
            )
            .peer_policy(peer)
            .operator_policy(operator)
            .channel_grant(grant)
    }

    #[test]
    fn valid_profile_validates_the_chain_policy_and_capabilities() {
        let chain = chain_fixture(true);
        let profile = valid_builder(&chain).build().expect("valid profile");
        assert_eq!(profile.local_name().as_str(), "local.test");
        assert!(profile.peer_policy("endpoint.test").is_ok());
        assert!(profile.operator_policy(&[0x22; 32]).is_ok());
        assert!(profile
            .select_channel_grant(
                "audit",
                "portal.test",
                &[0x22; 32],
                profile.identity_certificate_digest()
            )
            .is_ok());
        assert_eq!(
            profile.discovery_encryption_public_key(),
            DiscoveryDecryptionKey::from_bytes([0x01; 32]).public_key()
        );
        assert_eq!(
            profile.discovery_verification_public_key(),
            DiscoverySigningKey::from_bytes([0x06; 32]).verifying_key()
        );
    }

    #[test]
    fn profile_rejects_key_chain_and_mapping_failures_with_distinct_errors() {
        let chain = chain_fixture(true);
        let mismatched_key = KeyPair::generate().expect("mismatched key");
        let mismatch = valid_builder(&chain)
            .identity_signing_key_pkcs8_der(&mismatched_key.serialize_der())
            .expect("mismatched key input")
            .build();
        assert!(matches!(
            mismatch,
            Err(InvalidTrustProfile::KeyCertificateMismatch)
        ));

        let no_ca = chain_fixture(false);
        assert!(matches!(
            valid_builder(&no_ca).build(),
            Err(InvalidTrustProfile::IdentityCertificateConstraints)
        ));

        let second_root = chain_fixture(true);
        let wrong_root = valid_builder(&chain)
            .root_certificate_der(second_root.root_der)
            .build();
        assert!(matches!(
            wrong_root,
            Err(InvalidTrustProfile::RootDoesNotSignIdentity)
        ));

        let duplicate_peer = {
            let endpoint_digest = identity_certificate_digest(&chain.identity_der);
            let peer_decryption = DiscoveryDecryptionKey::from_bytes([0x12; 32]);
            let peer_signing = DiscoverySigningKey::from_bytes([0x13; 32]);
            PeerPolicy::new(
                "endpoint.test",
                endpoint_digest,
                peer_decryption.public_key(),
                peer_signing.verifying_key().to_bytes(),
                Vec::new(),
            )
            .expect("duplicate peer")
        };
        assert!(matches!(
            valid_builder(&chain).peer_policy(duplicate_peer).build(),
            Err(InvalidTrustProfile::DuplicateServerName)
        ));

        let duplicate_operator = {
            let key = DiscoveryDecryptionKey::from_bytes([0x14; 32]);
            let signing = DiscoverySigningKey::from_bytes([0x15; 32]);
            OperatorPolicy::new(
                [0x22; 32],
                "other-operator.test",
                key.public_key(),
                signing.verifying_key().to_bytes(),
                Vec::new(),
            )
            .expect("duplicate operator")
        };
        assert!(matches!(
            valid_builder(&chain)
                .operator_policy(duplicate_operator)
                .build(),
            Err(InvalidTrustProfile::DuplicateOperatorIdentity)
        ));

        let endpoint_digest = identity_certificate_digest(&chain.identity_der);
        let peer_key = DiscoveryDecryptionKey::from_bytes([0x16; 32]);
        let peer_signing = DiscoverySigningKey::from_bytes([0x17; 32]);
        let operator_key = DiscoveryDecryptionKey::from_bytes([0x18; 32]);
        let operator_signing = DiscoverySigningKey::from_bytes([0x19; 32]);
        let grant = ChannelGrant::new(
            "unlisted",
            "portal.test",
            [0x20; 32],
            1,
            [0x21; 32],
            endpoint_digest,
        )
        .expect("unlisted grant");
        let peer = PeerPolicy::new(
            "endpoint.test",
            endpoint_digest,
            peer_key.public_key(),
            peer_signing.verifying_key().to_bytes(),
            Vec::new(),
        )
        .expect("unlisted peer");
        let operator = OperatorPolicy::new(
            [0x21; 32],
            "operator.test",
            operator_key.public_key(),
            operator_signing.verifying_key().to_bytes(),
            Vec::new(),
        )
        .expect("unlisted operator");
        assert!(matches!(
            PortalTrustProfile::builder()
                .root_certificate_der(chain.root_der.clone())
                .identity_certificate_der(chain.identity_der.clone())
                .identity_signing_key_pkcs8_der(&chain.identity_key_der)
                .expect("identity key")
                .local_name("local.test")
                .discovery_private_key([0x01; 32])
                .discovery_signing_key([0x06; 32])
                .peer_policy(peer)
                .operator_policy(operator)
                .channel_grant(grant)
                .build(),
            Err(InvalidTrustProfile::InvalidRelationship)
        ));
    }

    #[test]
    fn grant_and_lifecycle_boundaries_reject_invalid_values() {
        assert!(ChannelGrant::new("audit", "portal.test", [0x11; 32], 1, [0; 32], [1; 32]).is_ok());
        assert!(ChannelGrant::new("audit", "portal.test", [0x11; 32], 4, [0; 32], [1; 32]).is_ok());
        assert_eq!(
            ChannelGrant::new("audit", "portal.test", [0x11; 32], 0, [0; 32], [1; 32]),
            Err(ChannelGrantError::InvalidQuorumWidth { actual: 0 })
        );
        assert_eq!(
            ChannelGrant::new("audit", "portal.test", [0x11; 32], 5, [0; 32], [1; 32]),
            Err(ChannelGrantError::InvalidQuorumWidth { actual: 5 })
        );
        assert_eq!(
            LifecycleParameters::new(0, 1, 1, 1, 1, 0, 1, 1, 1, 1),
            Err(ParameterError::Zero {
                field: "leaf_lifetime_seconds"
            })
        );
        assert_eq!(
            LifecycleParameters::new(1, 1, 1, 1, 1, 0, 0, 1, 1, 1),
            Err(ParameterError::Zero {
                field: "max_concurrent_handshakes"
            })
        );
    }

    #[test]
    fn profile_debug_and_capability_debug_redact_secret_bytes() {
        let chain = chain_fixture(true);
        let profile = valid_builder(&chain).build().expect("valid profile");
        let profile_debug = format!("{profile:?}");
        assert!(!profile_debug.contains("11".repeat(32).as_str()));
        assert!(!profile_debug.contains("01010101"));
        assert!(!format!("{:?}", profile.discovery_decryption_capability())
            .contains("01".repeat(32).as_str()));
        assert!(!format!("{:?}", profile.discovery_signing_capability())
            .contains("06".repeat(32).as_str()));
        assert!(!format!("{:?}", profile.channel_grants()[0]).contains("11".repeat(32).as_str()));
    }

    #[test]
    fn unavailable_or_untrusted_clock_fails_closed() {
        let chain = chain_fixture(true);
        let profile = valid_builder(&chain).build().expect("valid profile");
        assert_eq!(profile.trusted_time(), Err(ClockError::Unavailable));

        struct UntrustedClock;
        impl LocalClock for UntrustedClock {
            fn sample(&self) -> Result<ClockSample, ClockError> {
                Ok(ClockSample::untrusted(1_000))
            }
        }

        let profile = valid_builder(&chain)
            .clock(Arc::new(UntrustedClock))
            .build()
            .expect("valid profile");
        assert_eq!(profile.trusted_time(), Err(ClockError::Untrusted));
    }

    #[test]
    fn noncanonical_local_name_is_rejected() {
        let chain = chain_fixture(true);
        assert!(matches!(
            valid_builder(&chain).local_name("Local.test").build(),
            Err(InvalidTrustProfile::NonCanonicalName(
                CanonicalNameError::Uppercase
            ))
        ));
    }
}
