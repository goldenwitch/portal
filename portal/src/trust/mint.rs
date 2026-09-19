use std::fmt;

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

use super::{
    DiscoveryDecryptionKey, DiscoverySigningKey, InvalidTrustProfile, PortalTrustProfileBuilder,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintError(String);

impl fmt::Display for MintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for MintError {}

pub struct MintedRoot {
    certificate_der: Vec<u8>,
    key_der: Vec<u8>,
}

impl MintedRoot {
    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate_der
    }
}

pub struct MintedPortal {
    root_certificate_der: Vec<u8>,
    identity_certificate_der: Vec<u8>,
    identity_key_der: Vec<u8>,
    discovery_private_key: [u8; 32],
    discovery_signing_key: [u8; 32],
}

impl MintedPortal {
    pub fn identity_certificate_der(&self) -> &[u8] {
        &self.identity_certificate_der
    }

    pub fn identity_key_der(&self) -> &[u8] {
        &self.identity_key_der
    }

    pub fn identity_certificate_digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};

        Sha256::digest(&self.identity_certificate_der)
            .as_slice()
            .try_into()
            .expect("SHA-256 digests are 32 bytes")
    }

    pub fn discovery_encryption_public_key(&self) -> [u8; 32] {
        DiscoveryDecryptionKey::from_bytes(self.discovery_private_key).public_key()
    }

    pub fn discovery_verification_public_key(&self) -> [u8; 32] {
        DiscoverySigningKey::from_bytes(self.discovery_signing_key)
            .verifying_key()
            .to_bytes()
    }

    pub fn profile_builder(
        &self,
        local_name: impl Into<String>,
    ) -> Result<PortalTrustProfileBuilder, InvalidTrustProfile> {
        let mut builder = super::PortalTrustProfile::builder()
            .root_certificate_der(self.root_certificate_der.clone())
            .identity_certificate_der(self.identity_certificate_der.clone())
            .identity_signing_key_pkcs8_der(&self.identity_key_der)
            .map_err(InvalidTrustProfile::InvalidKeyMaterial)?
            .local_name(local_name)
            .discovery_private_key(self.discovery_private_key)
            .discovery_signing_key(self.discovery_signing_key);
        builder = builder
            .expected_discovery_encryption_key(self.discovery_encryption_public_key())
            .expected_discovery_verification_key(self.discovery_verification_public_key());
        Ok(builder)
    }
}

pub fn mint_root() -> Result<MintedRoot, MintError> {
    let root_key = KeyPair::generate().map_err(|error| MintError(error.to_string()))?;
    let mut root_params = CertificateParams::new(Vec::<String>::new())
        .map_err(|error| MintError(error.to_string()))?;
    root_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let root = CertifiedIssuer::self_signed(root_params, root_key)
        .map_err(|error| MintError(error.to_string()))?;
    Ok(MintedRoot {
        certificate_der: root.der().to_vec(),
        key_der: root.key().serialize_der(),
    })
}

pub fn mint_portal(root: &MintedRoot) -> Result<MintedPortal, MintError> {
    let root_key = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(root.key_der.clone()),
        &PKCS_ECDSA_P256_SHA256,
    )
    .map_err(|error| MintError(error.to_string()))?;
    let root_certificate = CertificateDer::from(root.certificate_der.clone());
    let root_issuer = Issuer::from_ca_cert_der(&root_certificate, root_key)
        .map_err(|error| MintError(error.to_string()))?;

    let identity_key = KeyPair::generate().map_err(|error| MintError(error.to_string()))?;
    let mut identity_params = CertificateParams::new(Vec::<String>::new())
        .map_err(|error| MintError(error.to_string()))?;
    identity_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    identity_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let identity = identity_params
        .signed_by(&identity_key, &root_issuer)
        .map_err(|error| MintError(error.to_string()))?;

    let mut discovery_private_key = [0u8; 32];
    getrandom::fill(&mut discovery_private_key).map_err(|error| MintError(error.to_string()))?;
    let mut discovery_signing_key = [0u8; 32];
    getrandom::fill(&mut discovery_signing_key).map_err(|error| MintError(error.to_string()))?;

    Ok(MintedPortal {
        root_certificate_der: root.certificate_der.clone(),
        identity_certificate_der: identity.der().to_vec(),
        identity_key_der: identity_key.serialize_der(),
        discovery_private_key,
        discovery_signing_key,
    })
}
