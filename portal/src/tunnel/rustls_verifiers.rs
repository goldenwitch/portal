use std::sync::Arc;

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
    DigitallySignedStruct, DistinguishedName, Error as RustlsError, SignatureScheme,
};

use crate::trust::PortalTrustProfile;

use super::verify::{verify_operator_chain, verify_server_chain};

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
