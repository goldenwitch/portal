use std::{fmt, sync::Arc};

use p256::ecdsa::VerifyingKey;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
    DigitallySignedStruct, DistinguishedName, Error as RustlsError, SignatureScheme,
};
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

#[derive(Debug)]
pub(crate) struct PortalServerVerifier {
    profile: Arc<PortalTrustProfile>,
    server_name: String,
    expected_digest: [u8; 32],
}

enum SignatureVersion {
    Tls12,
    Tls13,
}

fn verify_signature(
    version: SignatureVersion,
    message: &[u8],
    cert: &CertificateDer<'_>,
    dss: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, RustlsError> {
    let algorithms = &rustls::crypto::ring::default_provider().signature_verification_algorithms;
    match version {
        SignatureVersion::Tls12 => verify_tls12_signature(message, cert, dss, algorithms),
        SignatureVersion::Tls13 => verify_tls13_signature(message, cert, dss, algorithms),
    }
}

fn supported_signature_schemes() -> Vec<SignatureScheme> {
    vec![SignatureScheme::ECDSA_NISTP256_SHA256]
}

impl PortalServerVerifier {
    pub(crate) fn new(
        profile: Arc<PortalTrustProfile>,
        server_name: String,
        expected_digest: [u8; 32],
    ) -> Self {
        Self {
            profile,
            server_name,
            expected_digest,
        }
    }
}

impl ServerCertVerifier for PortalServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        if server_name.to_str() != self.server_name {
            return Err(RustlsError::General("server name mismatch".to_owned()));
        }
        let mut chain = Vec::with_capacity(intermediates.len() + 1);
        chain.push(end_entity.clone());
        chain.extend(intermediates.iter().cloned());
        verify_server_chain(
            &self.profile,
            &chain,
            &self.server_name,
            &self.expected_digest,
        )
        .map_err(|_| RustlsError::General("server certificate rejected".to_owned()))?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_signature(SignatureVersion::Tls12, message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_signature(SignatureVersion::Tls13, message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        supported_signature_schemes()
    }
}

#[derive(Debug)]
pub(crate) struct PortalClientVerifier {
    profile: Arc<PortalTrustProfile>,
}

impl PortalClientVerifier {
    pub(crate) fn new(profile: Arc<PortalTrustProfile>) -> Self {
        Self { profile }
    }
}

impl ClientCertVerifier for PortalClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, RustlsError> {
        let mut chain = Vec::with_capacity(intermediates.len() + 1);
        chain.push(end_entity.clone());
        chain.extend(intermediates.iter().cloned());
        verify_operator_chain(&self.profile, &chain)
            .map_err(|_| RustlsError::General("client certificate rejected".to_owned()))?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_signature(SignatureVersion::Tls12, message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_signature(SignatureVersion::Tls13, message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        supported_signature_schemes()
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa,
        Issuer, KeyPair, KeyUsagePurpose, SanType, SerialNumber, PKCS_ECDSA_P256_SHA256,
    };
    use rustls::{
        pki_types::{CertificateDer, UnixTime},
        server::danger::ClientCertVerifier,
    };
    use time::OffsetDateTime;

    use super::*;
    use crate::trust::{
        identity_certificate_digest, ClockError, ClockSample, IdentitySigningKey, LocalClock,
        PortalTrustProfile, SystemClock, UnavailableClock,
    };

    struct Fixture {
        profile: Arc<PortalTrustProfile>,
        root_der: Vec<u8>,
        root_key_der: Vec<u8>,
        identity_der: Vec<u8>,
        identity_key_der: Vec<u8>,
    }

    fn fixture() -> Fixture {
        let root_key = KeyPair::generate().expect("root key");
        let mut root_params = CertificateParams::new(Vec::<String>::new()).expect("root params");
        root_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let root = CertifiedIssuer::self_signed(root_params, root_key).expect("root");
        let identity_key = KeyPair::generate().expect("identity key");
        let mut identity_params =
            CertificateParams::new(Vec::<String>::new()).expect("identity params");
        identity_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        identity_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let identity = identity_params
            .signed_by(&identity_key, &root)
            .expect("identity");
        let root_der = root.der().to_vec();
        let root_key_der = root.key().serialize_der();
        let identity_der = identity.der().to_vec();
        let identity_key_der = identity_key.serialize_der();
        let profile = PortalTrustProfile::builder()
            .root_certificate_der(root_der.clone())
            .identity_certificate_der(identity_der.clone())
            .identity_signing_key(
                IdentitySigningKey::from_pkcs8_der(&identity_key_der).expect("identity key"),
            )
            .local_name("endpoint.test")
            .discovery_private_key([1; 32])
            .discovery_signing_key([2; 32])
            .clock(Arc::new(SystemClock))
            .build()
            .expect("profile");
        Fixture {
            profile,
            root_der,
            root_key_der,
            identity_der,
            identity_key_der,
        }
    }

    fn leaf(
        identity_der: &[u8],
        identity_key_der: &[u8],
        eku: ExtendedKeyUsagePurpose,
        not_before: Option<OffsetDateTime>,
        not_after: Option<OffsetDateTime>,
    ) -> Vec<CertificateDer<'static>> {
        let identity_key = KeyPair::from_pkcs8_der_and_sign_algo(
            &rustls::pki_types::PrivatePkcs8KeyDer::from(identity_key_der.to_vec()),
            &PKCS_ECDSA_P256_SHA256,
        )
        .expect("identity key pair");
        let identity_certificate = CertificateDer::from(identity_der.to_vec());
        let issuer =
            Issuer::from_ca_cert_der(&identity_certificate, identity_key).expect("identity issuer");
        let leaf_key = KeyPair::generate().expect("leaf key");
        let mut params =
            CertificateParams::new(vec!["endpoint.test".to_owned()]).expect("leaf params");
        params.serial_number = Some(SerialNumber::from(1u64));
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![eku];
        params.subject_alt_names = vec![SanType::DnsName("endpoint.test".try_into().unwrap())];
        if let Some(value) = not_before {
            params.not_before = value;
        }
        if let Some(value) = not_after {
            params.not_after = value;
        }
        let leaf = params.signed_by(&leaf_key, &issuer).expect("leaf");
        vec![
            CertificateDer::from(leaf.der().to_vec()),
            CertificateDer::from(identity_der.to_vec()),
        ]
    }

    fn expected_digest(identity_der: &[u8]) -> [u8; 32] {
        identity_certificate_digest(identity_der)
    }

    struct FixedClock(i64);

    impl LocalClock for FixedClock {
        fn sample(&self) -> Result<ClockSample, ClockError> {
            Ok(ClockSample::trusted(self.0))
        }
    }

    fn profile_at(fixture: &Fixture, clock: Arc<dyn LocalClock>) -> Arc<PortalTrustProfile> {
        PortalTrustProfile::builder()
            .root_certificate_der(fixture.root_der.clone())
            .identity_certificate_der(fixture.identity_der.clone())
            .identity_signing_key(
                IdentitySigningKey::from_pkcs8_der(&fixture.identity_key_der)
                    .expect("identity key"),
            )
            .local_name("endpoint.test")
            .discovery_private_key([1; 32])
            .discovery_signing_key([2; 32])
            .clock(clock)
            .build()
            .expect("profile")
    }

    #[test]
    fn certificate_validity_uses_clamped_time_with_skew_boundaries() {
        let fixture = fixture();
        let now = OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .expect("whole second");
        let profile = profile_at(
            &fixture,
            Arc::new(FixedClock(now.unix_timestamp())) as Arc<dyn LocalClock>,
        );
        let leaf_ending_within_skew = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ServerAuth,
            Some(now - time::Duration::seconds(60)),
            Some(now - time::Duration::seconds(1)),
        );
        assert!(verify_server_chain(
            &profile,
            &leaf_ending_within_skew,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .is_ok());

        let leaf_starting_within_skew = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ServerAuth,
            Some(now + time::Duration::seconds(1)),
            Some(now + time::Duration::seconds(60)),
        );
        assert!(verify_server_chain(
            &profile,
            &leaf_starting_within_skew,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .is_ok());

        let leaf_ending_outside_skew = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ServerAuth,
            Some(now - time::Duration::seconds(90)),
            Some(now - time::Duration::seconds(31)),
        );
        assert!(verify_server_chain(
            &profile,
            &leaf_ending_outside_skew,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .is_err());

        let unavailable = profile_at(&fixture, Arc::new(UnavailableClock));
        let valid = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ServerAuth,
            None,
            None,
        );
        let error = verify_server_chain(
            &unavailable,
            &valid,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .expect_err("unavailable time must fail closed");
        assert_eq!(
            error.downcast_ref::<TunnelFailure>(),
            Some(&TunnelFailure::ClockUnavailable)
        );
    }

    #[test]
    fn invalid_signature_wrong_eku_and_outside_validity_are_rejected() {
        let fixture = fixture();
        let valid = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ServerAuth,
            None,
            None,
        );
        let mut invalid_signature = valid[0].as_ref().to_vec();
        let last = invalid_signature.last_mut().expect("signature bytes");
        *last ^= 1;
        let invalid_signature_chain = vec![
            CertificateDer::from(invalid_signature),
            CertificateDer::from(fixture.identity_der.clone()),
        ];
        assert!(verify_server_chain(
            &fixture.profile,
            &invalid_signature_chain,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .is_err());

        let wrong_eku = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ClientAuth,
            None,
            None,
        );
        assert!(verify_server_chain(
            &fixture.profile,
            &wrong_eku,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .is_err());

        let future = OffsetDateTime::now_utc() + time::Duration::days(365);
        let future_end = future + time::Duration::days(1);
        let outside_validity = leaf(
            &fixture.identity_der,
            &fixture.identity_key_der,
            ExtendedKeyUsagePurpose::ServerAuth,
            Some(future),
            Some(future_end),
        );
        assert!(verify_server_chain(
            &fixture.profile,
            &outside_validity,
            "endpoint.test",
            &expected_digest(&fixture.identity_der),
        )
        .is_err());
    }

    #[test]
    fn identity_without_key_cert_sign_or_path_limit_is_rejected() {
        for (is_ca, key_usage) in [
            (true, KeyUsagePurpose::DigitalSignature),
            (true, KeyUsagePurpose::KeyCertSign),
        ] {
            let fixture = fixture();
            let root_key = KeyPair::from_pkcs8_der_and_sign_algo(
                &rustls::pki_types::PrivatePkcs8KeyDer::from(fixture.root_key_der.clone()),
                &PKCS_ECDSA_P256_SHA256,
            )
            .expect("root key");
            let root_certificate = CertificateDer::from(fixture.root_der.clone());
            let root_issuer =
                Issuer::from_ca_cert_der(&root_certificate, root_key).expect("root issuer");
            let identity_key = KeyPair::generate().expect("alternate identity key");
            let mut identity_params =
                CertificateParams::new(Vec::<String>::new()).expect("alternate identity params");
            identity_params.is_ca = if is_ca {
                IsCa::Ca(BasicConstraints::Unconstrained)
            } else {
                IsCa::NoCa
            };
            identity_params.key_usages = vec![key_usage];
            let identity = identity_params
                .signed_by(&identity_key, &root_issuer)
                .expect("alternate identity");
            let chain = leaf(
                identity.der(),
                &identity_key.serialize_der(),
                ExtendedKeyUsagePurpose::ServerAuth,
                None,
                None,
            );
            assert!(verify_server_chain(
                &fixture.profile,
                &chain,
                "endpoint.test",
                &expected_digest(identity.der()),
            )
            .is_err());
        }
    }

    #[test]
    fn client_certificate_verifier_requires_a_certificate() {
        let fixture = fixture();
        let verifier = PortalClientVerifier::new(fixture.profile);
        assert!(verifier.client_auth_mandatory());
        assert!(verifier
            .verify_client_cert(
                &CertificateDer::from(vec![0]),
                &[],
                UnixTime::since_unix_epoch(Duration::from_secs(0)),
            )
            .is_err());
    }
}
