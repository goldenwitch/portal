use std::{sync::Arc, vec::Vec};

use ed25519_dalek::{Signature, VerifyingKey};
use hpke::{
    aead::ChaCha20Poly1305,
    kdf::HkdfSha256,
    kem::{Kem, X25519HkdfSha256},
    setup_receiver, setup_sender, Deserializable, OpModeR, OpModeS, Serializable,
};
use sha2::{Digest, Sha256};

use crate::{
    trust::{ChannelGrant, Encoder, Parser, PeerPolicy, PortalTrustProfile},
    BoardEndpoint, DiscoveryError, ProtocolError, RendezvousContext,
};

pub const PDP_MAGIC: &[u8; 4] = b"PDP2";
// authentication.md §Discovery packet fixes the 312-byte B, 333-byte M, 457-byte packet, 64-byte signature, 32-byte encapsulated key, and 16-byte AEAD tag limits.
pub const MAX_BOOTSTRAP_BYTES: usize = 312;
pub const MAX_MESSAGE_BYTES: usize = 333;
pub const MAX_PACKET_BYTES: usize = 457;
const SIGNATURE_BYTES: usize = 64;
const ENCAPSULATED_KEY_BYTES: usize = 32;
const AEAD_TAG_BYTES: usize = 16;

type DiscoveryKem = X25519HkdfSha256;
type DiscoveryKdf = HkdfSha256;
type DiscoveryAead = ChaCha20Poly1305;

pub(crate) struct PacketCandidate {
    pub(crate) generation: u64,
    pub(crate) round: u64,
    pub(crate) bootstrap: RendezvousContext,
}

pub(crate) fn seal(
    profile: &Arc<PortalTrustProfile>,
    grant: &ChannelGrant,
    endpoint: BoardEndpoint,
    generation: u64,
    round: u64,
    bootstrap: &RendezvousContext,
) -> Result<Vec<u8>, DiscoveryError> {
    validate_endpoint_profile(profile, grant, bootstrap)?;
    let operator = profile
        .operator_policy(grant.operator_identity_digest())
        .map_err(|_| DiscoveryError::PeerNotAuthorized)?;
    if !operator
        .permitted_grants()
        .contains(&grant.selector_for_policy())
    {
        return Err(DiscoveryError::PeerNotAuthorized);
    }

    let endpoint_verification_key = profile.discovery_verification_public_key().to_bytes();
    let context = discovery_context(
        grant,
        &endpoint_verification_key,
        operator.discovery_encryption_key(),
    )?;
    let bootstrap_bytes = bootstrap.encode_board_payload();
    if bootstrap_bytes.len() > MAX_BOOTSTRAP_BYTES {
        return Err(DiscoveryError::InvalidMessage);
    }
    let message = discovery_message(endpoint, generation, round, &bootstrap_bytes)?;
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(DiscoveryError::InvalidMessage);
    }
    let signature_input = signature_input(&context, &message)?;
    let signature = profile
        .discovery_signing_capability()
        .sign(&signature_input);
    let mut plaintext = Encoder::new();
    plaintext
        .push_v(&message)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    plaintext.push_bytes(&signature);

    let info = hpke_info(&context)?;
    let recipient =
        <DiscoveryKem as Kem>::PublicKey::from_bytes(operator.discovery_encryption_key())
            .map_err(|_| DiscoveryError::InvalidConfiguration)?;
    let mut entropy = [0u8; 32];
    getrandom::fill(&mut entropy).map_err(|_| DiscoveryError::EntropyUnavailable)?;
    let mut rng = FixedRng::new(entropy);
    let (encapped_key, mut sender) = setup_sender::<DiscoveryAead, DiscoveryKdf, DiscoveryKem, _>(
        &OpModeS::Base,
        &recipient,
        &info,
        &mut rng,
    )
    .map_err(|_| DiscoveryError::DiscoveryAuthenticationFailed)?;
    let ciphertext = sender
        .seal(&plaintext.finish(), &[])
        .map_err(|_| DiscoveryError::DiscoveryAuthenticationFailed)?;
    if ciphertext.len() > MAX_MESSAGE_BYTES + SIGNATURE_BYTES + AEAD_TAG_BYTES + 4 {
        return Err(DiscoveryError::InvalidMessage);
    }

    let mut packet = Vec::with_capacity(4 + ENCAPSULATED_KEY_BYTES + 4 + ciphertext.len());
    packet.extend_from_slice(PDP_MAGIC);
    packet.extend_from_slice(&encapped_key.to_bytes());
    packet.extend_from_slice(
        &u32::try_from(ciphertext.len())
            .map_err(|_| DiscoveryError::InvalidMessage)?
            .to_be_bytes(),
    );
    packet.extend_from_slice(&ciphertext);
    // authentication.md §Discovery packet rejects packets over 457 bytes before HPKE open.
    if packet.len() > MAX_PACKET_BYTES {
        return Err(DiscoveryError::InvalidMessage);
    }
    Ok(packet)
}

pub(crate) fn open(
    profile: &Arc<PortalTrustProfile>,
    grant: &ChannelGrant,
    peer_policy: &PeerPolicy,
    endpoint: BoardEndpoint,
    packet: &[u8],
) -> Result<Option<PacketCandidate>, DiscoveryError> {
    if packet.len() > MAX_PACKET_BYTES {
        return Err(DiscoveryError::InvalidMessage);
    }
    if packet.len() < PDP_MAGIC.len() || &packet[..PDP_MAGIC.len()] != PDP_MAGIC {
        return Err(if packet.starts_with(b"PDP1") {
            DiscoveryError::UnsupportedVersion
        } else {
            DiscoveryError::InvalidMessage
        });
    }
    let mut parser = Parser::new(&packet[PDP_MAGIC.len()..]);
    let encapped = parser
        .read_bytes(ENCAPSULATED_KEY_BYTES)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let ciphertext = parser
        .read_v_with_limit(MAX_MESSAGE_BYTES + SIGNATURE_BYTES + AEAD_TAG_BYTES + 4)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    parser
        .finish()
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    if ciphertext.len() < AEAD_TAG_BYTES {
        return Err(DiscoveryError::InvalidMessage);
    }

    if profile.identity_certificate_digest() != grant.operator_identity_digest()
        || profile
            .channel_grant_by_selector(&grant.selector_for_policy())
            .is_err()
        || peer_policy.endpoint_identity_digest() != grant.endpoint_identity_digest()
        || !peer_policy
            .permitted_grants()
            .contains(&grant.selector_for_policy())
    {
        return Err(DiscoveryError::PeerNotAuthorized);
    }
    let context = discovery_context(
        grant,
        peer_policy.discovery_verification_key(),
        &profile.discovery_encryption_public_key(),
    )?;
    let info = hpke_info(&context)?;
    let private_key = <DiscoveryKem as Kem>::PrivateKey::from_bytes(
        &profile
            .discovery_decryption_capability()
            .private_key_bytes(),
    )
    .map_err(|_| DiscoveryError::InvalidConfiguration)?;
    let encapped_key = <DiscoveryKem as Kem>::EncappedKey::from_bytes(encapped)
        .map_err(|_| DiscoveryError::DiscoveryAuthenticationFailed)?;
    let mut receiver = match setup_receiver::<DiscoveryAead, DiscoveryKdf, DiscoveryKem>(
        &OpModeR::Base,
        &private_key,
        &encapped_key,
        &info,
    ) {
        Ok(receiver) => receiver,
        Err(_) => return Ok(None),
    };
    let plaintext = match receiver.open(ciphertext, &[]) {
        Ok(plaintext) => plaintext,
        Err(_) => return Ok(None),
    };

    let mut plaintext_parser = Parser::new(&plaintext);
    let message = plaintext_parser
        .read_v_with_limit(MAX_MESSAGE_BYTES)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let signature = plaintext_parser
        .read_bytes(SIGNATURE_BYTES)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    plaintext_parser
        .finish()
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let mut signature_bytes = [0u8; SIGNATURE_BYTES];
    signature_bytes.copy_from_slice(signature);
    let verifying_key = VerifyingKey::from_bytes(peer_policy.discovery_verification_key())
        .map_err(|_| DiscoveryError::InvalidConfiguration)?;
    let signature = Signature::from_bytes(&signature_bytes);
    // authentication.md §Discovery packet requires strict signature verification before candidate acceptance.
    if verifying_key
        .verify_strict(&signature_input(&context, message)?, &signature)
        .is_err()
    {
        return Ok(None);
    }

    let (signed_endpoint, generation, round, bootstrap) = parse_message(message)?;
    if signed_endpoint != endpoint.index() || signed_endpoint >= crate::BOARD_ENDPOINT_COUNT {
        return Ok(None);
    }
    if bootstrap.server_name() != peer_policy.server_name().as_str() {
        return Ok(None);
    }
    Ok(Some(PacketCandidate {
        generation,
        round,
        bootstrap,
    }))
}

fn validate_endpoint_profile(
    profile: &PortalTrustProfile,
    grant: &ChannelGrant,
    bootstrap: &RendezvousContext,
) -> Result<(), DiscoveryError> {
    if profile.identity_certificate_digest() != grant.endpoint_identity_digest()
        || bootstrap.server_name() != profile.local_name().as_str()
        || profile
            .channel_grant_by_selector(&grant.selector_for_policy())
            .is_err()
    {
        return Err(DiscoveryError::PeerNotAuthorized);
    }
    Ok(())
}

fn discovery_context(
    grant: &ChannelGrant,
    endpoint_verification_key: &[u8; 32],
    operator_encryption_key: &[u8; 32],
) -> Result<Vec<u8>, DiscoveryError> {
    let mut encoder = Encoder::new();
    encoder
        .push_text("portal.discovery.context.v2")
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    encoder
        .push_text(grant.domain())
        .and_then(|_| encoder.push_text(grant.channel_id()))
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    encoder.push_bytes(grant.endpoint_identity_digest());
    encoder.push_bytes(grant.operator_identity_digest());
    encoder.push_bytes(endpoint_verification_key);
    encoder.push_bytes(operator_encryption_key);
    Ok(encoder.finish())
}

fn discovery_message(
    endpoint: BoardEndpoint,
    generation: u64,
    round: u64,
    bootstrap: &[u8],
) -> Result<Vec<u8>, DiscoveryError> {
    let mut encoder = Encoder::new();
    encoder.push_u8(endpoint.index() as u8);
    encoder.push_u64(generation);
    encoder.push_u64(round);
    encoder
        .push_v(bootstrap)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    Ok(encoder.finish())
}

fn parse_message(message: &[u8]) -> Result<(usize, u64, u64, RendezvousContext), DiscoveryError> {
    let mut parser = Parser::new(message);
    let endpoint = usize::from(
        parser
            .read_u8()
            .map_err(|_| DiscoveryError::InvalidMessage)?,
    );
    let generation = parser
        .read_u64()
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let round = parser
        .read_u64()
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let bootstrap = parser
        .read_v_with_limit(MAX_BOOTSTRAP_BYTES)
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    parser
        .finish()
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let bootstrap =
        RendezvousContext::decode_board_payload(bootstrap).map_err(|error| match error {
            ProtocolError::UnsupportedVersion => DiscoveryError::UnsupportedVersion,
            ProtocolError::InvalidMessage => DiscoveryError::InvalidMessage,
        })?;
    Ok((endpoint, generation, round, bootstrap))
}

fn signature_input(context: &[u8], message: &[u8]) -> Result<Vec<u8>, DiscoveryError> {
    let mut encoder = Encoder::new();
    encoder
        .push_text("portal.discovery.signature.v2")
        .and_then(|_| encoder.push_v(context))
        .and_then(|_| encoder.push_v(message))
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    Ok(encoder.finish())
}

fn hpke_info(context: &[u8]) -> Result<[u8; 32], DiscoveryError> {
    let mut encoder = Encoder::new();
    encoder
        .push_text("portal.discovery.hpke.v2")
        .and_then(|_| encoder.push_v(context))
        .map_err(|_| DiscoveryError::InvalidMessage)?;
    let digest = Sha256::digest(encoder.finish());
    Ok(digest.into())
}

struct FixedRng {
    bytes: [u8; 32],
    offset: usize,
}

impl FixedRng {
    fn new(bytes: [u8; 32]) -> Self {
        Self { bytes, offset: 0 }
    }
}

impl hpke::rand_core::RngCore for FixedRng {
    fn next_u32(&mut self) -> u32 {
        let mut bytes = [0u8; 4];
        self.fill_bytes(&mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn next_u64(&mut self) -> u64 {
        let mut bytes = [0u8; 8];
        self.fill_bytes(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    fn fill_bytes(&mut self, destination: &mut [u8]) {
        let end = self.offset.saturating_add(destination.len());
        if end > self.bytes.len() {
            panic!("fixed discovery RNG exhausted");
        }
        destination.copy_from_slice(&self.bytes[self.offset..end]);
        self.offset = end;
    }

    fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), hpke::rand_core::Error> {
        self.fill_bytes(destination);
        Ok(())
    }
}

impl hpke::rand_core::CryptoRng for FixedRng {}

#[cfg(test)]
mod tests {
    use super::*;
    use hpke::{kem::Kem, setup_receiver, setup_sender, OpModeR, OpModeS};

    fn hex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16).expect("hex") as u8;
                let low = (pair[1] as char).to_digit(16).expect("hex") as u8;
                (high << 4) | low
            })
            .collect()
    }

    #[test]
    fn hpke_rfc_9180_appendix_a2_vector() {
        let (sk_recipient, recipient) = <DiscoveryKem as Kem>::derive_keypair(&hex(
            "1ac01f181fdf9f352797655161c58b75c656a6cc2716dcb66372da835542e1df",
        ));
        assert_eq!(
            recipient.to_bytes().as_slice(),
            hex("4310ee97d88cc1f088a5576c77ab0cf5c3ac797f3d95139c6c84b5429c59662a")
        );
        let mut rng = FixedRng::new(
            hex("909a9b35d3dc4713a5e72a4da274b55d3d3821a37e5d099e74a647db583a904b")
                .try_into()
                .expect("ephemeral key"),
        );
        let (encapped, mut sender) = setup_sender::<DiscoveryAead, DiscoveryKdf, DiscoveryKem, _>(
            &OpModeS::Base,
            &recipient,
            &hex("4f6465206f6e2061204772656369616e2055726e"),
            &mut rng,
        )
        .expect("sender setup");
        assert_eq!(
            encapped.to_bytes().as_slice(),
            hex("1afa08d3dec047a643885163f1180476fa7ddb54c6a8029ea33f95796bf2ac4a")
        );
        let ciphertext = sender
            .seal(
                &hex("4265617574792069732074727574682c20747275746820626561757479"),
                &hex("436f756e742d30"),
            )
            .expect("seal");
        assert_eq!(ciphertext, hex("1c5250d8034ec2b784ba2cfd69dbdb8af406cfe3ff938e131f0def8c8b60b4db21993c62ce81883d2dd1b51a28"));
        let mut receiver = setup_receiver::<DiscoveryAead, DiscoveryKdf, DiscoveryKem>(
            &OpModeR::Base,
            &sk_recipient,
            &encapped,
            &hex("4f6465206f6e2061204772656369616e2055726e"),
        )
        .expect("receiver setup");
        assert_eq!(
            receiver
                .open(&ciphertext, &hex("436f756e742d30"))
                .expect("open"),
            hex("4265617574792069732074727574682c20747275746820626561757479")
        );
    }

    #[test]
    fn ed25519_rfc_8032_vector_1() {
        let signing = ed25519_dalek::SigningKey::from_bytes(
            &hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
                .try_into()
                .expect("seed"),
        );
        let signature = ed25519_dalek::Signer::sign(&signing, b"");
        assert_eq!(
            signature.to_bytes().as_slice(),
            hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")
        );
        signing
            .verifying_key()
            .verify_strict(b"", &signature)
            .expect("strict verification");
    }

    #[test]
    fn discovery_fixture_vectors_match_conformance() {
        let grant = ChannelGrant::new(
            "audit",
            "portal.test",
            [0x11; 32],
            2,
            [0x22; 32],
            [0x33; 32],
        )
        .expect("grant");
        let bootstrap =
            RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x44; 32])
                .expect("bootstrap");
        let context = discovery_context(&grant, &[0x66; 32], &[0x77; 32]).expect("context");
        let message = discovery_message(
            BoardEndpoint::from_index(3).expect("endpoint"),
            7,
            11,
            &bootstrap.encode_board_payload(),
        )
        .expect("message");
        let signature_input = signature_input(&context, &message).expect("signature input");
        let info = hpke_info(&context).expect("info");
        let expected_context = hex("0000001b706f7274616c2e646973636f766572792e636f6e746578742e76320000000b706f7274616c2e746573740000000561756469743333333333333333333333333333333333333333333333333333333333333333222222222222222222222222222222222222222222222222222222222222222266666666666666666666666666666666666666666666666666666666666666667777777777777777777777777777777777777777777777777777777777777777");
        let expected_message = hex("030000000000000007000000000000000b0000003c50524232047f00000111c10000000d656e64706f696e742e746573744444444444444444444444444444444444444444444444444444444444444444");
        assert_eq!(context, expected_context);
        assert_eq!(message, expected_message);
        let mut expected_signature_input = Encoder::new();
        expected_signature_input
            .push_text("portal.discovery.signature.v2")
            .expect("signature label");
        expected_signature_input
            .push_v(&expected_context)
            .expect("signature context");
        expected_signature_input
            .push_v(&expected_message)
            .expect("signature message");
        assert_eq!(signature_input, expected_signature_input.finish());
        assert_eq!(signature_input.len(), 305);
        assert_eq!(
            info.as_slice(),
            hex("898cd8fba8f2a266b99fa55c9137a468cc3af9e88bbfbb5489a1c78a64f17f56")
        );
    }
}
