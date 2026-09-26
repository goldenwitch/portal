use std::fmt;

use p256::ecdsa::VerifyingKey;
use rustls::pki_types::CertificateDer;
use x509_parser::{extensions::GeneralName, parse_x509_certificate};

use crate::trust::{identity_certificate_digest, PortalTrustProfile};

use super::{TunnelError, TunnelFailure};

// authentication.md §Certificate profile restricts certificates to P-256 and ECDSA-SHA256.
const EC_PUBLIC_KEY_OID: &str = "1.2.840.10045.2.1";
const P256_CURVE_OID: &str = "1.2.840.10045.3.1.7";
const ECDSA_SHA256_OID: &str = "1.2.840.10045.4.3.2";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerRole {
    Endpoint,
    Operator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ValidityInterval {
    pub(crate) lower: i64,
    pub(crate) upper: i64,
}

#[derive(Clone)]
pub(crate) struct PeerCredential {
    pub(crate) identity_certificate_digest: [u8; 32],
    pub(crate) leaf_public_key: Vec<u8>,
    pub(crate) interval: ValidityInterval,
    pub(crate) chain: Vec<CertificateDer<'static>>,
}

impl fmt::Debug for PeerCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerCredential")
            .field(
                "identity_certificate_digest",
                &self.identity_certificate_digest,
            )
            .field("leaf_public_key", &"<public key>")
            .field("interval", &self.interval)
            .finish()
    }
}

pub(crate) fn verify_server_chain(
    profile: &PortalTrustProfile,
    chain: &[CertificateDer<'_>],
    server_name: &str,
    expected_digest: &[u8; 32],
) -> Result<PeerCredential, TunnelError> {
    let peer = verify_chain(profile, chain, PeerRole::Endpoint)?;
    if peer.identity_certificate_digest != *expected_digest {
        return Err(TunnelFailure::PeerNotAuthorized.into());
    }
    let leaf = parse_certificate(chain.first().ok_or(TunnelFailure::MissingPeerCertificate)?)?;
    validate_leaf_name(&leaf, server_name)?;
    Ok(peer)
}

pub(crate) fn verify_operator_chain(
    profile: &PortalTrustProfile,
    chain: &[CertificateDer<'_>],
) -> Result<PeerCredential, TunnelError> {
    let peer = verify_chain(profile, chain, PeerRole::Operator)?;
    let policy = profile
        .operator_policy(&peer.identity_certificate_digest)
        .map_err(|_| TunnelFailure::PeerNotAuthorized)?;
    let leaf = parse_certificate(chain.first().ok_or(TunnelFailure::MissingPeerCertificate)?)?;
    validate_leaf_name(&leaf, policy.canonical_name().as_str())?;
    Ok(peer)
}

pub(crate) fn local_path_interval(profile: &PortalTrustProfile) -> Result<(i64, i64), TunnelError> {
    let root_der = CertificateDer::from(profile.root_trust_anchor().to_owned());
    let identity_der = CertificateDer::from(profile.identity_certificate_der().to_owned());
    let root = parse_certificate(&root_der)?;
    let identity = parse_certificate(&identity_der)?;
    validate_supported_certificate(&root)?;
    validate_supported_certificate(&identity)?;
    validate_critical_extensions(&root)?;
    validate_identity_constraints(&identity)?;
    if root.subject().as_raw() != identity.issuer().as_raw()
        || root.verify_signature(None).is_err()
        || identity.verify_signature(Some(root.public_key())).is_err()
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let interval = interval_for(&[&root, &identity])?;
    Ok((interval.lower, interval.upper))
}

fn verify_chain(
    profile: &PortalTrustProfile,
    chain: &[CertificateDer<'_>],
    role: PeerRole,
) -> Result<PeerCredential, TunnelError> {
    if chain.len() != 2 {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let leaf = parse_certificate(&chain[0])?;
    let identity = parse_certificate(&chain[1])?;
    let root_der = CertificateDer::from(profile.root_trust_anchor().to_owned());
    let root = parse_certificate(&root_der)?;
    validate_supported_certificate(&root)?;
    validate_supported_certificate(&identity)?;
    validate_supported_certificate(&leaf)?;
    validate_critical_extensions(&root)?;
    validate_identity_constraints(&identity)?;
    validate_leaf_constraints(&leaf, &identity, role)?;
    if root.subject().as_raw() != identity.issuer().as_raw()
        || root.verify_signature(None).is_err()
        || identity.verify_signature(Some(root.public_key())).is_err()
        || identity.subject().as_raw() != leaf.issuer().as_raw()
        || leaf.verify_signature(Some(identity.public_key())).is_err()
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    if let Some(eku) = identity
        .extended_key_usage()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
    {
        let permits_role = eku.value.any
            || match role {
                PeerRole::Endpoint => eku.value.server_auth,
                PeerRole::Operator => eku.value.client_auth,
            };
        if !permits_role {
            return Err(TunnelFailure::CredentialInvalid.into());
        }
    }
    let certificates = [&root, &identity, &leaf];
    let interval = interval_for(&certificates)?;
    let now = profile
        .trusted_time()
        .map_err(|_| TunnelFailure::ClockUnavailable)?;
    validate_interval(profile, &certificates, interval, now)?;
    let leaf_not_before = leaf.validity().not_before.timestamp();
    let leaf_not_after = leaf.validity().not_after.timestamp();
    let leaf_span = leaf_not_after
        .checked_sub(leaf_not_before)
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if leaf_span <= 0
        || u64::try_from(leaf_span).map_err(|_| TunnelFailure::CredentialInvalid)?
            > profile.parameters().max_peer_leaf_span_seconds()
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let identity_certificate_digest = identity_certificate_digest(chain[1].as_ref());
    let leaf_public_key = leaf.public_key().subject_public_key.data.to_vec();
    Ok(PeerCredential {
        identity_certificate_digest,
        leaf_public_key,
        interval,
        chain: chain
            .iter()
            .cloned()
            .map(CertificateDer::into_owned)
            .collect(),
    })
}

fn validate_leaf_constraints(
    leaf: &x509_parser::certificate::X509Certificate<'_>,
    _identity: &x509_parser::certificate::X509Certificate<'_>,
    role: PeerRole,
) -> Result<(), TunnelError> {
    let basic_constraints = leaf
        .basic_constraints()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if !basic_constraints.critical || basic_constraints.value.ca {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let key_usage = leaf
        .key_usage()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if !key_usage.critical
        || !key_usage.value.digital_signature()
        || key_usage.value.key_cert_sign()
        || key_usage.value.key_encipherment()
        || key_usage.value.key_agreement()
        || key_usage.value.data_encipherment()
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let eku = leaf
        .extended_key_usage()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .ok_or(TunnelFailure::CredentialInvalid)?;
    let exact_eku = !eku.value.any
        && !eku.value.code_signing
        && !eku.value.email_protection
        && !eku.value.time_stamping
        && !eku.value.ocsp_signing
        && eku.value.other.is_empty()
        && match role {
            PeerRole::Endpoint => eku.value.server_auth && !eku.value.client_auth,
            PeerRole::Operator => eku.value.client_auth && !eku.value.server_auth,
        };
    if !exact_eku {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    validate_critical_extensions(leaf)?;
    Ok(())
}

fn validate_leaf_name(
    leaf: &x509_parser::certificate::X509Certificate<'_>,
    expected_name: &str,
) -> Result<(), TunnelError> {
    let sans = leaf
        .subject_alternative_name()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if sans.value.general_names.len() != 1
        || !matches!(
            sans.value.general_names.first(),
            Some(GeneralName::DNSName(name)) if *name == expected_name
        )
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    Ok(())
}

fn validate_identity_constraints(
    identity: &x509_parser::certificate::X509Certificate<'_>,
) -> Result<(), TunnelError> {
    let basic_constraints = identity
        .basic_constraints()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if !basic_constraints.critical
        || !basic_constraints.value.ca
        || basic_constraints.value.path_len_constraint != Some(0)
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let key_usage = identity
        .key_usage()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if !key_usage.critical || !key_usage.value.key_cert_sign() {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    validate_critical_extensions(identity)?;
    Ok(())
}

fn validate_supported_certificate(
    certificate: &x509_parser::certificate::X509Certificate<'_>,
) -> Result<(), TunnelError> {
    let public_key = certificate.public_key();
    let curve = public_key
        .algorithm
        .parameters
        .as_ref()
        .and_then(|parameters| parameters.as_oid().ok())
        .map(|oid| oid.to_id_string());
    if public_key.algorithm.algorithm.to_id_string() != EC_PUBLIC_KEY_OID
        || curve.as_deref() != Some(P256_CURVE_OID)
        || certificate.signature_algorithm.algorithm.to_id_string() != ECDSA_SHA256_OID
        || VerifyingKey::from_sec1_bytes(&public_key.subject_public_key.data).is_err()
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    Ok(())
}

fn validate_critical_extensions(
    certificate: &x509_parser::certificate::X509Certificate<'_>,
) -> Result<(), TunnelError> {
    // authentication.md §Certificate profile defines the complete allowed critical-extension set.
    for extension in certificate.extensions() {
        if extension.critical
            && !matches!(
                extension.oid.to_id_string().as_str(),
                "2.5.29.14" | "2.5.29.15" | "2.5.29.17" | "2.5.29.19" | "2.5.29.35" | "2.5.29.37"
            )
        {
            return Err(TunnelFailure::CredentialInvalid.into());
        }
    }
    Ok(())
}

fn interval_for(
    certificates: &[&x509_parser::certificate::X509Certificate<'_>],
) -> Result<ValidityInterval, TunnelError> {
    let lower = certificates
        .iter()
        .map(|certificate| certificate.validity().not_before.timestamp())
        .max()
        .ok_or(TunnelFailure::CredentialInvalid)?;
    let upper = certificates
        .iter()
        .map(|certificate| certificate.validity().not_after.timestamp())
        .min()
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if lower >= upper {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    Ok(ValidityInterval { lower, upper })
}

fn validate_interval(
    profile: &PortalTrustProfile,
    certificates: &[&x509_parser::certificate::X509Certificate<'_>],
    interval: ValidityInterval,
    now: i64,
) -> Result<(), TunnelError> {
    let skew = i128::from(profile.parameters().clock_skew_seconds());
    let now = i128::from(now);
    let latest_allowed = now
        .checked_add(skew)
        .ok_or(TunnelFailure::CredentialInvalid)?;
    let earliest_allowed = now
        .checked_sub(skew)
        .ok_or(TunnelFailure::CredentialInvalid)?;
    if i128::from(interval.lower) > latest_allowed || earliest_allowed > i128::from(interval.upper)
    {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    let clamped_time = now
        .max(i128::from(interval.lower))
        .min(i128::from(interval.upper));
    let validation_time = if clamped_time == i128::from(interval.upper) {
        clamped_time
            .checked_sub(1)
            .ok_or(TunnelFailure::CredentialInvalid)?
    } else {
        clamped_time
    };
    for certificate in certificates {
        let not_before = i128::from(certificate.validity().not_before.timestamp());
        let not_after = i128::from(certificate.validity().not_after.timestamp());
        if not_before > validation_time || validation_time >= not_after {
            return Err(TunnelFailure::CredentialInvalid.into());
        }
    }
    Ok(())
}

fn parse_certificate<'a>(
    certificate: &'a CertificateDer<'a>,
) -> Result<x509_parser::certificate::X509Certificate<'a>, TunnelError> {
    let (remaining, certificate) = parse_x509_certificate(certificate.as_ref())
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    if !remaining.is_empty() {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    Ok(certificate)
}

pub(crate) fn extract_peer_chain(
    connection: &quinn::Connection,
) -> Result<Vec<CertificateDer<'static>>, TunnelError> {
    let identity = connection
        .peer_identity()
        .ok_or(TunnelFailure::MissingPeerCertificate)?;
    let identity = identity
        .downcast::<Vec<CertificateDer<'static>>>()
        .map_err(|_| TunnelFailure::MissingPeerCertificate)?;
    if identity.len() != 2 {
        return Err(TunnelFailure::CredentialInvalid.into());
    }
    Ok(*identity)
}
