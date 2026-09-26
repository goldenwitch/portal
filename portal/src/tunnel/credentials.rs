use p256::{ecdsa::SigningKey, pkcs8::EncodePrivateKey};
use rcgen::{
    CertificateParams, ExtendedKeyUsagePurpose, Issuer, KeyPair, KeyUsagePurpose, SanType,
    SerialNumber, PKCS_ECDSA_P256_SHA256,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use time::OffsetDateTime;

use crate::trust::{CanonicalName, PortalTrustProfile};

use super::{verify::local_path_interval, TunnelError, TunnelFailure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CredentialRole {
    Endpoint,
    Operator,
}

pub(crate) struct IssuedCredential {
    pub(crate) chain: Vec<CertificateDer<'static>>,
    pub(crate) key: PrivateKeyDer<'static>,
}

pub(crate) fn issue_leaf(
    profile: &PortalTrustProfile,
    role: CredentialRole,
    name: &CanonicalName,
) -> Result<IssuedCredential, TunnelError> {
    let now = profile
        .trusted_time()
        .map_err(|_| TunnelFailure::ClockUnavailable)?;
    let (local_lower, local_upper) = local_path_interval(profile)?;
    let skew = i64::try_from(profile.parameters().clock_skew_seconds())
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    let not_before = local_lower.max(
        now.checked_sub(skew)
            .ok_or(TunnelFailure::CredentialInvalid)?,
    );
    let not_after = local_upper.min(
        now.checked_add(
            i64::try_from(profile.parameters().leaf_lifetime_seconds())
                .map_err(|_| TunnelFailure::CredentialInvalid)?,
        )
        .ok_or(TunnelFailure::CredentialInvalid)?,
    );
    if not_before > now || now >= not_after || not_after <= not_before {
        return Err(TunnelFailure::CredentialInvalid.into());
    }

    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|_| TunnelFailure::CredentialInvalid)?;
    if serial.iter().all(|byte| *byte == 0) {
        serial[15] = 1;
    }

    let leaf_signing_key = fresh_p256_key()?;
    let leaf_private_key = leaf_signing_key
        .to_pkcs8_der()
        .map_err(|_| TunnelFailure::CredentialInvalid)?
        .as_bytes()
        .to_vec();
    let leaf_key_pair = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(leaf_private_key.clone()),
        &PKCS_ECDSA_P256_SHA256,
    )
    .map_err(|_| TunnelFailure::CredentialInvalid)?;
    let identity_private_key = profile
        .identity_signing_key_pkcs8_der()
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    let identity_key_pair = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(identity_private_key),
        &PKCS_ECDSA_P256_SHA256,
    )
    .map_err(|_| TunnelFailure::CredentialInvalid)?;
    let identity_certificate = CertificateDer::from(profile.identity_certificate_der().to_owned());
    let issuer = Issuer::from_ca_cert_der(&identity_certificate, identity_key_pair)
        .map_err(|_| TunnelFailure::CredentialInvalid)?;

    let mut params = CertificateParams::new(vec![name.as_str().to_owned()])
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    params.serial_number = Some(SerialNumber::from_slice(&serial));
    params.is_ca = rcgen::IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![match role {
        CredentialRole::Endpoint => ExtendedKeyUsagePurpose::ServerAuth,
        CredentialRole::Operator => ExtendedKeyUsagePurpose::ClientAuth,
    }];
    params.subject_alt_names = vec![SanType::DnsName(
        name.as_str()
            .try_into()
            .map_err(|_| TunnelFailure::CredentialInvalid)?,
    )];
    params.not_before = OffsetDateTime::from_unix_timestamp(not_before)
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    params.not_after = OffsetDateTime::from_unix_timestamp(not_after)
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    let certificate = params
        .signed_by(&leaf_key_pair, &issuer)
        .map_err(|_| TunnelFailure::CredentialInvalid)?;
    let leaf_der = certificate.der().to_vec();
    let chain = vec![
        CertificateDer::from(leaf_der.clone()),
        CertificateDer::from(profile.identity_certificate_der().to_owned()),
    ];
    Ok(IssuedCredential {
        chain,
        key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_private_key)),
    })
}

fn fresh_p256_key() -> Result<SigningKey, TunnelError> {
    loop {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| TunnelFailure::CredentialInvalid)?;
        if let Ok(key) = SigningKey::from_slice(&bytes) {
            return Ok(key);
        }
    }
}
