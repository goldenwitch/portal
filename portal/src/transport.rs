// SPDX-License-Identifier: BUSL-1.1
//! TLS 1.3 and QUIC as the Protocol block fixes them: the Dropspot transport of Step 6 and the
//! pinned tunnel keys of Steps 10 and 11.

use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use portal_core::{
    crypto::Sha256,
    failure::Failure,
    knock::{self, Pin},
};
use quinn::{
    IdleTimeout, TransportConfig, VarInt,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error as TlsError, SignatureScheme,
    client::{
        ResolvesClientCert, Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{
        CryptoProvider, ring as provider, verify_tls13_signature,
        verify_tls13_signature_with_raw_key,
    },
    pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer,
        UnixTime,
    },
    server::{
        ClientHello, NoServerSessionStorage, ResolvesServerCert,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::CertifiedKey,
    version::TLS13,
};
use zeroize::Zeroizing;

const ALPN: &[u8] = b"h3";

/// The Protocol block's cipher suites and key exchanges.
fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        cipher_suites: vec![
            provider::cipher_suite::TLS13_AES_128_GCM_SHA256,
            provider::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        ],
        kx_groups: vec![provider::kx_group::X25519, provider::kx_group::SECP256R1],
        ..provider::default_provider()
    })
}

/// QUIC transport settings: a `max_idle_timeout`, and with `keep_alive`, Step 11's keep-alive.
fn transport(idle_timeout: Duration, keep_alive: bool) -> Arc<TransportConfig> {
    Arc::new(transport_config(idle_timeout, keep_alive))
}

fn transport_config(idle_timeout: Duration, keep_alive: bool) -> TransportConfig {
    let mut transport = TransportConfig::default();
    transport.max_idle_timeout(Some(
        IdleTimeout::try_from(idle_timeout).unwrap_or(IdleTimeout::from(VarInt::MAX)),
    ));
    // A zero max_idle_timeout disables it (RFC 9000, 10.1), and with it the keep-alive.
    if keep_alive && !idle_timeout.is_zero() {
        transport.keep_alive_interval(Some(idle_timeout / 2));
    }
    transport
}

/// A tunnel's QUIC transport settings. QUIC takes all the pipe gives it: what the pipe gives is
/// within the session's window (Step 12), and a bound of QUIC's own, across streams, would have
/// them wait for one another. A Dropspot's connections keep QUIC's bound, since anyone opens them.
fn tunnel_transport(idle_timeout: Duration) -> TransportConfig {
    let mut transport = transport_config(idle_timeout, true);
    transport.send_window(u64::MAX);
    transport
}

/// The unspecified address of `peer`'s family, on any port.
pub(crate) fn unspecified(peer: SocketAddr) -> SocketAddr {
    match peer {
        SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    }
}

fn client_tls(
    verifier: Arc<dyn ServerCertVerifier>,
) -> rustls::ConfigBuilder<rustls::ClientConfig, rustls::client::WantsClientCert> {
    rustls::ClientConfig::builder_with_provider(crypto_provider())
        .with_protocol_versions(&[&TLS13])
        .expect("the provider supports TLS 1.3")
        .dangerous()
        .with_custom_certificate_verifier(verifier)
}

fn finish_client(
    mut tls: rustls::ClientConfig,
    transport: Arc<TransportConfig>,
) -> quinn::ClientConfig {
    tls.alpn_protocols = vec![ALPN.to_vec()];
    // No SNI (Steps 6 and 11); no 0-RTT or resumption (Step 11), for Dropspots too.
    tls.enable_sni = false;
    tls.enable_early_data = false;
    tls.resumption = Resumption::disabled();
    let crypto =
        QuicClientConfig::try_from(tls).expect("the provider has TLS13_AES_128_GCM_SHA256");
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport);
    config.token_store(Arc::new(quinn::NoneTokenStore));
    config
}

fn finish_server(
    mut tls: rustls::ServerConfig,
    transport: Arc<TransportConfig>,
) -> quinn::ServerConfig {
    tls.alpn_protocols = vec![ALPN.to_vec()];
    // No 0-RTT, session tickets, or resumption (Step 11), for Dropspots too.
    tls.max_early_data_size = 0;
    tls.send_tls13_tickets = 0;
    tls.session_storage = Arc::new(NoServerSessionStorage {});
    let crypto =
        QuicServerConfig::try_from(tls).expect("the provider has TLS13_AES_128_GCM_SHA256");
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport);
    // Step 11: a connection stays with the source its knock admitted, so the pitcher sends
    // `disable_active_migration`.
    config.migration(false);
    config
}

/// The caller's side of Step 6's Dropspot transport.
pub fn dropspot_client(deadline: Duration) -> quinn::ClientConfig {
    let tls = client_tls(Arc::new(UnverifiedDropspot)).with_no_client_auth();
    finish_client(tls, transport(deadline, false))
}

/// The Dropspot's side of Step 6's transport, with a fresh self-signed certificate.
pub fn dropspot_server() -> Result<quinn::ServerConfig, TlsError> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|error| TlsError::General(error.to_string()))?;
    let certificate = rcgen::CertificateParams::new(Vec::<String>::new())
        .and_then(|params| params.self_signed(&key))
        .map_err(|error| TlsError::General(error.to_string()))?;
    let private = Zeroizing::new(key.serialize_der());
    let tls = rustls::ServerConfig::builder_with_provider(crypto_provider())
        .with_protocol_versions(&[&TLS13])
        .expect("the provider supports TLS 1.3")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(private.to_vec())),
        )?;
    Ok(finish_server(
        tls,
        transport(Duration::from_secs(30), false),
    ))
}

/// Accepts whatever certificate a Dropspot presents: Step 6's transport has callers not verify
/// it.
#[derive(Debug)]
struct UnverifiedDropspot;

impl ServerCertVerifier for UnverifiedDropspot {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls13RequiredForQuic,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &crypto_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// A tunnel key and its pin. TLS reaches the private key only through this value: once it is
/// dropped, no handshake can use the key again, though rustls keeps its configuration for as
/// long as the connection lives.
pub struct TunnelKey {
    slot: Arc<KeySlot>,
    pin: Pin,
    /// The component that fills the `pin` role, which pins this key and checks its peer's.
    hash: Sha256,
}

/// The one place a tunnel key's TLS configurations find it.
#[derive(Debug)]
struct KeySlot(Mutex<Option<Arc<CertifiedKey>>>);

impl KeySlot {
    fn key(&self) -> Option<Arc<CertifiedKey>> {
        self.0.lock().expect("key slot lock").clone()
    }
}

impl ResolvesClientCert for KeySlot {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        self.key()
    }

    fn only_raw_public_keys(&self) -> bool {
        true
    }

    fn has_certs(&self) -> bool {
        true
    }
}

impl ResolvesServerCert for KeySlot {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.key()
    }

    fn only_raw_public_keys(&self) -> bool {
        true
    }
}

impl Drop for TunnelKey {
    fn drop(&mut self) {
        self.slot.0.lock().expect("key slot lock").take();
    }
}

impl TunnelKey {
    /// Draws a fresh key pair from secure entropy, pinned by `hash`, the component that fills
    /// the `pin` role.
    pub fn generate(hash: Sha256) -> Result<Self, TlsError> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|error| TlsError::General(error.to_string()))?;
        let private = Zeroizing::new(key.serialize_der());
        let signing = crypto_provider()
            .key_provider
            .load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                private.to_vec(),
            )))?;
        let spki = signing
            .public_key()
            .ok_or_else(|| TlsError::General("a P-256 key has a public key".into()))?
            .as_ref()
            .to_vec();
        let pin = knock::pin(&hash, &spki);
        let certified = CertifiedKey::new(vec![CertificateDer::from(spki)], signing);
        Ok(Self {
            slot: Arc::new(KeySlot(Mutex::new(Some(Arc::new(certified))))),
            pin,
            hash,
        })
    }

    pub fn pin(&self) -> &Pin {
        &self.pin
    }

    /// The catcher's side of Step 11: present this key and accept only the pitcher's `pin_p`.
    pub fn dial_config(
        &self,
        pin_p: Pin,
        idle_timeout: Duration,
    ) -> (quinn::ClientConfig, PinCheck) {
        let check = PinCheck::new(pin_p, self.hash);
        let tls = client_tls(Arc::new(check.clone())).with_client_cert_resolver(self.slot.clone());
        let transport = Arc::new(tunnel_transport(idle_timeout));
        (finish_client(tls, transport), check)
    }

    /// The pitcher's side of Step 11: present this key and require the catcher's `pin_c`. The
    /// catcher may hold `requests` HTTP/3 requests open at once: Step 12's control request and
    /// one for each stream.
    pub fn accept_config(
        &self,
        pin_c: Pin,
        idle_timeout: Duration,
        requests: u64,
    ) -> (quinn::ServerConfig, PinCheck) {
        let check = PinCheck::new(pin_c, self.hash);
        let tls = rustls::ServerConfig::builder_with_provider(crypto_provider())
            .with_protocol_versions(&[&TLS13])
            .expect("the provider supports TLS 1.3")
            .with_client_cert_verifier(Arc::new(check.clone()))
            .with_cert_resolver(self.slot.clone());
        let mut transport = tunnel_transport(idle_timeout);
        transport.max_concurrent_bidi_streams(VarInt::from_u64(requests).unwrap_or(VarInt::MAX));
        (finish_server(tls, Arc::new(transport)), check)
    }
}

impl fmt::Debug for TunnelKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TunnelKey([REDACTED])")
    }
}

/// Accepts only an RFC 7250 raw public key with one pin, and records a mismatch.
#[derive(Debug, Clone)]
pub struct PinCheck {
    expected: Pin,
    hash: Sha256,
    mismatched: Arc<AtomicBool>,
}

impl PinCheck {
    fn new(expected: Pin, hash: Sha256) -> Self {
        Self {
            expected,
            hash,
            mismatched: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Whether the peer presented a key without the expected pin.
    pub fn mismatched(&self) -> bool {
        self.mismatched.load(Ordering::SeqCst)
    }

    /// A failed handshake's category: `PeerNotAuthorized` if the peer's key lacked the pin.
    pub(crate) fn failure(&self) -> Failure {
        if self.mismatched() {
            Failure::PeerNotAuthorized
        } else {
            Failure::InvalidState
        }
    }

    fn check(&self, spki: &CertificateDer<'_>) -> Result<(), TlsError> {
        if knock::pins_match(&knock::pin(&self.hash, spki.as_ref()), &self.expected) {
            Ok(())
        } else {
            self.mismatched.store(true, Ordering::SeqCst);
            Err(TlsError::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn signature(
        message: &[u8],
        spki: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        // Tunnel keys sign with ECDSA-SHA256 on P-256 and nothing else.
        if dss.scheme != SignatureScheme::ECDSA_NISTP256_SHA256 {
            return Err(TlsError::PeerMisbehaved(
                rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme,
            ));
        }
        verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(spki.as_ref()),
            dss,
            &crypto_provider().signature_verification_algorithms,
        )
    }
}

impl ServerCertVerifier for PinCheck {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if !intermediates.is_empty() {
            return Err(TlsError::InvalidCertificate(CertificateError::BadEncoding));
        }
        self.check(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls13RequiredForQuic,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Self::signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for PinCheck {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        if !intermediates.is_empty() {
            return Err(TlsError::InvalidCertificate(CertificateError::BadEncoding));
        }
        self.check(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls13RequiredForQuic,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Self::signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Duration = Duration::from_secs(5);

    fn loopback() -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
    }

    /// Serves one handshake under `config`, returning whether it completed.
    async fn serve(config: quinn::ServerConfig) -> (SocketAddr, tokio::task::JoinHandle<bool>) {
        let endpoint = quinn::Endpoint::server(config, loopback()).unwrap();
        let address = endpoint.local_addr().unwrap();
        let task = tokio::spawn(async move {
            // The client's key is checked in its last flight, before the server completes.
            let completed = endpoint.accept().await.unwrap().await.is_ok();
            endpoint.close(0u32.into(), b"");
            completed
        });
        (address, task)
    }

    /// Dials `address`, keeping a completed connection open until the server has decided.
    async fn dial(config: quinn::ClientConfig, address: SocketAddr) -> Option<quinn::Connection> {
        let endpoint = quinn::Endpoint::client(loopback()).unwrap();
        let connecting = endpoint.connect_with(config, address, "127.0.0.1").unwrap();
        connecting.await.ok()
    }

    #[tokio::test]
    async fn the_two_pinned_keys_complete_a_handshake() {
        let (pitcher, catcher) = (
            TunnelKey::generate(Sha256).unwrap(),
            TunnelKey::generate(Sha256).unwrap(),
        );
        let (server, server_check) = pitcher.accept_config(*catcher.pin(), IDLE, 1);
        let (address, served) = serve(server).await;
        let (client, client_check) = catcher.dial_config(*pitcher.pin(), IDLE);
        let _connection = dial(client, address).await.expect("a connection");
        assert!(served.await.unwrap());
        assert!(!server_check.mismatched() && !client_check.mismatched());
    }

    /// Neither task that runs a connection has a turn while this writes, so nothing is
    /// acknowledged, and a write waits if QUIC has a bound that it meets.
    async fn takes_sixteen_full_streams(connection: &quinn::Connection) -> bool {
        let mut opened = Vec::new();
        for _ in 0..16 {
            opened.push(connection.open_bi().await.unwrap().0);
        }
        let full = vec![0; 1 << 20];
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        opened.iter_mut().all(|stream| {
            let write = std::pin::pin!(stream.write_all(&full));
            write.poll(&mut context).is_ready()
        })
    }

    #[tokio::test]
    async fn a_tunnel_takes_many_full_streams_at_once_from_either_side() {
        let (pitcher, catcher) = (
            TunnelKey::generate(Sha256).unwrap(),
            TunnelKey::generate(Sha256).unwrap(),
        );
        let (server, _) = pitcher.accept_config(*catcher.pin(), IDLE, 16);
        let endpoint = quinn::Endpoint::server(server, loopback()).unwrap();
        let address = endpoint.local_addr().unwrap();
        let accepted = tokio::spawn(async move {
            let connection = endpoint.accept().await.unwrap().await.unwrap();
            (endpoint, connection)
        });
        let (client, _) = catcher.dial_config(*pitcher.pin(), IDLE);
        let caught = dial(client, address).await.expect("a connection");
        let (_endpoint, pitched) = accepted.await.unwrap();
        assert!(takes_sixteen_full_streams(&caught).await);
        assert!(takes_sixteen_full_streams(&pitched).await);
    }

    #[tokio::test]
    async fn a_key_whose_pin_differs_fails_on_either_side() {
        let (pitcher, catcher) = (
            TunnelKey::generate(Sha256).unwrap(),
            TunnelKey::generate(Sha256).unwrap(),
        );
        let other = TunnelKey::generate(Sha256).unwrap();

        let (server, server_check) = pitcher.accept_config(*other.pin(), IDLE, 1);
        let (address, served) = serve(server).await;
        let (client, _) = catcher.dial_config(*pitcher.pin(), IDLE);
        let _connection = dial(client, address).await;
        assert!(!served.await.unwrap());
        assert!(server_check.mismatched());

        let (server, _) = pitcher.accept_config(*catcher.pin(), IDLE, 1);
        let (address, served) = serve(server).await;
        let (client, client_check) = catcher.dial_config(*other.pin(), IDLE);
        assert!(dial(client, address).await.is_none());
        assert!(client_check.mismatched());
        assert!(!served.await.unwrap());
    }

    #[tokio::test]
    async fn a_dropped_tunnel_key_serves_no_further_handshake() {
        let (pitcher, catcher) = (
            TunnelKey::generate(Sha256).unwrap(),
            TunnelKey::generate(Sha256).unwrap(),
        );
        let (server, _) = pitcher.accept_config(*catcher.pin(), IDLE, 1);
        let (client, _) = catcher.dial_config(*pitcher.pin(), IDLE);
        drop(catcher);
        let (address, served) = serve(server).await;
        let _connection = dial(client, address).await;
        assert!(!served.await.unwrap(), "the catcher's key is gone");

        let catcher = TunnelKey::generate(Sha256).unwrap();
        let (server, _) = pitcher.accept_config(*catcher.pin(), IDLE, 1);
        let (client, _) = catcher.dial_config(*pitcher.pin(), IDLE);
        drop(pitcher);
        let (address, served) = serve(server).await;
        assert!(
            dial(client, address).await.is_none(),
            "the pitcher's key is gone"
        );
        assert!(!served.await.unwrap());
    }

    #[tokio::test]
    async fn a_missing_client_key_fails() {
        let (pitcher, catcher) = (
            TunnelKey::generate(Sha256).unwrap(),
            TunnelKey::generate(Sha256).unwrap(),
        );
        let (server, _) = pitcher.accept_config(*catcher.pin(), IDLE, 1);
        let (address, served) = serve(server).await;
        let tls = client_tls(Arc::new(PinCheck::new(*pitcher.pin(), Sha256))).with_no_client_auth();
        let _connection = dial(finish_client(tls, transport(IDLE, false)), address).await;
        assert!(!served.await.unwrap());
    }

    #[tokio::test]
    async fn a_certificate_is_never_accepted_for_a_raw_public_key() {
        let pitcher = TunnelKey::generate(Sha256).unwrap();
        // A certificate for a key whose pin the pitcher expects.
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let certificate = rcgen::CertificateParams::new(Vec::<String>::new())
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let pin_c = knock::pin(
            &Sha256,
            &rcgen::PublicKeyData::subject_public_key_info(&key),
        );
        let (server, _) = pitcher.accept_config(pin_c, IDLE, 1);
        let (address, served) = serve(server).await;
        let tls = client_tls(Arc::new(PinCheck::new(*pitcher.pin(), Sha256)))
            .with_client_auth_cert(
                vec![certificate.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .unwrap();
        let _connection = dial(finish_client(tls, transport(IDLE, false)), address).await;
        assert!(!served.await.unwrap());

        // And a catcher never accepts a pitcher's certificate.
        let catcher = TunnelKey::generate(Sha256).unwrap();
        let (address, served) = serve(dropspot_server().unwrap()).await;
        let (client, _) = catcher.dial_config(*pitcher.pin(), IDLE);
        assert!(dial(client, address).await.is_none());
        assert!(!served.await.unwrap());
    }
}
