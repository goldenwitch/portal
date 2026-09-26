use std::fmt;

use ed25519_dalek::VerifyingKey;

use super::{
    keys::{
        ChannelMacCapability, CHANNEL_SECRET_LENGTH, DISCOVERY_PUBLIC_KEY_LENGTH,
        IDENTITY_CERTIFICATE_DIGEST_LENGTH,
    },
    names::{CanonicalName, CanonicalNameError},
    parameters::MAX_QUORUM_WIDTH,
};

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
                    "channel grant quorum width {actual} is outside 1..={MAX_QUORUM_WIDTH}"
                )
            }
        }
    }
}

impl std::error::Error for ChannelGrantError {}

#[derive(Clone, PartialEq, Eq)]
pub struct ChannelGrant {
    pub(crate) channel_id: String,
    pub(crate) domain: String,
    secret: [u8; CHANNEL_SECRET_LENGTH],
    quorum_width: u8,
    pub(crate) identity_pair: OrderedIdentityPair,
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
        if !(1..=usize::from(MAX_QUORUM_WIDTH)).contains(&usize::from(quorum_width)) {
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

    pub(crate) fn selector(&self) -> GrantSelector {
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
    pub(crate) server_name: CanonicalName,
    endpoint_identity_digest: [u8; IDENTITY_CERTIFICATE_DIGEST_LENGTH],
    discovery_encryption_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    discovery_verification_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    pub(crate) permitted_grants: Vec<GrantSelector>,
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
    pub(crate) canonical_name: CanonicalName,
    discovery_encryption_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    discovery_verification_key: [u8; DISCOVERY_PUBLIC_KEY_LENGTH],
    pub(crate) permitted_grants: Vec<GrantSelector>,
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
