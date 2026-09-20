use p256::ecdsa::VerifyingKey as P256VerifyingKey;
use sha2::{Digest, Sha256};
use x509_parser::parse_x509_certificate;

use super::{
    keys::{IdentitySigningKey, IDENTITY_CERTIFICATE_DIGEST_LENGTH},
    profile::InvalidTrustProfile,
};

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

pub(crate) fn validate_identity_chain(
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
