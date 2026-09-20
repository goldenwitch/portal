use std::fmt;

use ed25519_dalek::{Signer as Ed25519Signer, SigningKey as Ed25519SigningKey, VerifyingKey};
use p256::{
    ecdsa::{Signature, SigningKey as P256SigningKey, VerifyingKey as P256VerifyingKey},
    pkcs8::{DecodePrivateKey, EncodePrivateKey},
};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};

use super::proof::{exporter_bound_proof, ProofError};

pub const IDENTITY_CERTIFICATE_DIGEST_LENGTH: usize = 32;
pub const CHANNEL_SECRET_LENGTH: usize = 32;
pub const DISCOVERY_PUBLIC_KEY_LENGTH: usize = 32;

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
    pub(crate) key: &'a [u8; CHANNEL_SECRET_LENGTH],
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
