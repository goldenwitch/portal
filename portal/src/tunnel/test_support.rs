use std::{sync::Arc, time::Duration};

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose, SanType, SerialNumber, PKCS_ECDSA_P256_SHA256,
};
use rustls::{
    pki_types::{CertificateDer, UnixTime},
    server::danger::ClientCertVerifier,
};
use time::OffsetDateTime;

use super::rustls_verifiers::PortalClientVerifier;
use super::verify::verify_server_chain;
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
    let mut params = CertificateParams::new(vec!["endpoint.test".to_owned()]).expect("leaf params");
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
            IdentitySigningKey::from_pkcs8_der(&fixture.identity_key_der).expect("identity key"),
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
        error.downcast_ref::<super::TunnelFailure>(),
        Some(&super::TunnelFailure::ClockUnavailable)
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
