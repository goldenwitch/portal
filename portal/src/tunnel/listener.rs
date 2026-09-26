use std::{net::SocketAddr, sync::Arc, time::Duration};

use h3_quinn::quinn::{self, crypto::rustls::QuicServerConfig, Endpoint};
use rustls::{
    crypto::CryptoProvider,
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::trust::{CanonicalName, OperatorPolicy, PortalTrustProfile};

use super::{
    credentials::{issue_leaf, CredentialRole},
    rustls_verifiers::PortalClientVerifier,
    verify::{extract_peer_chain, verify_operator_chain, PeerCredential},
    TunnelError, TunnelFailure,
};

const ALPN: &[u8] = b"h3";

pub struct PortalListener {
    endpoint: Endpoint,
    profile: Arc<PortalTrustProfile>,
    service_name: CanonicalName,
    handshake_slots: Arc<Semaphore>,
    pending_verification_slots: Arc<Semaphore>,
}

pub struct IncomingPortalConnection {
    pub(crate) connection: quinn::Connection,
    pub(crate) profile: Arc<PortalTrustProfile>,
    pub(crate) peer: PeerCredential,
    pub(crate) operator_policy: OperatorPolicy,
    pub(crate) sni: String,
    pub(crate) pending_verification_permit: OwnedSemaphorePermit,
}

impl PortalListener {
    pub fn bind(
        profile: Arc<PortalTrustProfile>,
        service_name: impl AsRef<str>,
        address: SocketAddr,
    ) -> Result<Self, TunnelError> {
        super::install_crypto_provider();
        let service_name = CanonicalName::parse(service_name.as_ref())
            .map_err(|_| TunnelFailure::InvalidServiceName)?;
        if service_name != *profile.local_name() {
            return Err(TunnelFailure::PeerNotAuthorized.into());
        }
        let tls_config = server_tls_config(profile.clone(), service_name.clone())?;
        let server_config =
            quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls_config)?));
        let endpoint = Endpoint::server(server_config, address)?;
        Ok(Self {
            endpoint,
            profile: profile.clone(),
            service_name,
            handshake_slots: Arc::new(Semaphore::new(
                profile.parameters().max_concurrent_handshakes() as usize,
            )),
            pending_verification_slots: Arc::new(Semaphore::new(
                profile.parameters().max_pending_verifications() as usize,
            )),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TunnelError> {
        Ok(self.endpoint.local_addr()?)
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn service_name(&self) -> &CanonicalName {
        &self.service_name
    }

    pub async fn accept(&self) -> Result<IncomingPortalConnection, TunnelError> {
        let _permit = self
            .handshake_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| TunnelFailure::HandshakeBudgetExceeded)?;
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or(TunnelFailure::HandshakeBudgetExceeded)?;
        let connection = tokio::time::timeout(
            Duration::from_secs(self.profile.parameters().handshake_budget_seconds()),
            incoming,
        )
        .await
        .map_err(|_| TunnelFailure::HandshakeBudgetExceeded)??;
        if !self.profile.is_active() {
            return Err(TunnelFailure::PublicationInactive.into());
        }
        let pending_verification_permit = self
            .pending_verification_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| TunnelFailure::CapacityExceeded)?;
        let chain = extract_peer_chain(&connection)?;
        let peer = verify_operator_chain(&self.profile, &chain)?;
        let operator_policy = self
            .profile
            .operator_policy(&peer.identity_certificate_digest)
            .map_err(|_| TunnelFailure::PeerNotAuthorized)?
            .clone();
        Ok(IncomingPortalConnection {
            connection,
            profile: self.profile.clone(),
            peer,
            operator_policy,
            sni: self.service_name.as_str().to_owned(),
            pending_verification_permit,
        })
    }

    pub fn close(&self, code: u32, reason: &[u8]) {
        self.endpoint.close(quinn::VarInt::from_u32(code), reason);
    }
}

impl IncomingPortalConnection {
    pub fn peer_identity_digest(&self) -> &[u8; 32] {
        &self.peer.identity_certificate_digest
    }

    pub fn peer_leaf_public_key(&self) -> &[u8] {
        &self.peer.leaf_public_key
    }

    pub fn peer_certificate_chain(&self) -> &[rustls::pki_types::CertificateDer<'static>] {
        &self.peer.chain
    }

    pub fn operator_policy(&self) -> &OperatorPolicy {
        &self.operator_policy
    }

    pub fn server_name(&self) -> &str {
        &self.sni
    }
}

fn server_tls_config(
    profile: Arc<PortalTrustProfile>,
    service_name: CanonicalName,
) -> Result<rustls::ServerConfig, TunnelError> {
    let provider = portal_provider();
    let mut config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(PortalClientVerifier::new(profile.clone())))
        .with_cert_resolver(Arc::new(ServerCertificateResolver {
            profile,
            service_name,
            provider,
        }));
    // authentication.md §Certificate profile requires full handshakes with early data, tickets, and resumption disabled.
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.max_early_data_size = 0;
    config.send_tls13_tickets = 0;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    Ok(config)
}

struct ServerCertificateResolver {
    profile: Arc<PortalTrustProfile>,
    service_name: CanonicalName,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for ServerCertificateResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerCertificateResolver")
            .field("service_name", &self.service_name)
            .finish()
    }
}

impl ResolvesServerCert for ServerCertificateResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        if client_hello.server_name() != Some(self.service_name.as_str())
            || !client_hello
                .alpn()
                .is_some_and(|mut protocols| protocols.any(|protocol| protocol == ALPN))
        {
            return None;
        }
        let issued =
            issue_leaf(&self.profile, CredentialRole::Endpoint, &self.service_name).ok()?;
        CertifiedKey::from_der(issued.chain, issued.key, &self.provider)
            .ok()
            .map(Arc::new)
    }
}

pub(crate) fn portal_provider() -> Arc<CryptoProvider> {
    let mut provider = rustls::crypto::ring::default_provider();
    provider.cipher_suites.retain(|suite| {
        matches!(
            suite.suite(),
            rustls::CipherSuite::TLS13_AES_128_GCM_SHA256
                | rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256
        )
    });
    Arc::new(provider)
}
