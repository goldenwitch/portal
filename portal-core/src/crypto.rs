//! The hash, MAC, AEAD, signature, and key agreement components a Protocol block composes. Each
//! is its own type, with the configuration it needs and the operation it provides.

use alloc::vec::Vec;
use core::fmt;

use chacha20poly1305::{AeadInOut, Key, KeyInit, Tag};
use curve25519_dalek::MontgomeryPoint;
use ed25519_dalek::Signer;
use hmac::Mac;
use sha2::Digest;
use zeroize::Zeroizing;

use crate::{
    encoding,
    entropy::{self, Entropy},
    failure::Failure,
    manifest::{Component, Components},
};

/// SHA-256 (FIPS 180-4), which takes no configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sha256;

impl Sha256 {
    /// `Hash(parts…)`.
    pub fn hash(&self, parts: &[&[u8]]) -> [u8; 32] {
        let mut hasher = sha2::Sha256::new();
        for part in parts {
            hasher.update(part);
        }
        hasher.finalize().into()
    }
}

impl Component for Sha256 {
    const ALGORITHM: &'static str = "SHA-256";

    fn read(configuration: &[(&str, &str)], _: &Components<'_>) -> Option<Self> {
        configuration.is_empty().then_some(Self)
    }
}

/// HMAC (RFC 2104) over the hash it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hmac {
    pub hash: Sha256,
}

impl Hmac {
    /// `MAC(key, Text(label) ‖ parts…)`.
    pub fn mac(&self, key: &[u8], label: &str, parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.keyed(key, label, parts).finalize().into_bytes().into())
    }

    /// Whether `tag` is `MAC(key, Text(label) ‖ parts…)`, compared in constant time.
    pub fn matches(&self, key: &[u8], label: &str, parts: &[&[u8]], tag: &[u8]) -> bool {
        self.keyed(key, label, parts).verify_slice(tag).is_ok()
    }

    fn keyed(&self, key: &[u8], label: &str, parts: &[&[u8]]) -> hmac::Hmac<sha2::Sha256> {
        // The hash this HMAC has decides which HMAC it is.
        let Sha256 = self.hash;
        let mut mac =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(key).expect("HMAC takes keys of any length");
        mac.update(&encoding::length_prefix(label.as_bytes()).expect("labels are short"));
        mac.update(label.as_bytes());
        for part in parts {
            mac.update(part);
        }
        mac
    }
}

impl Component for Hmac {
    const ALGORITHM: &'static str = "HMAC";

    fn read(configuration: &[(&str, &str)], components: &Components<'_>) -> Option<Self> {
        let [("hash", hash)] = configuration else {
            return None;
        };
        Some(Self {
            hash: components.resolve(hash)?,
        })
    }
}

/// ChaCha20-Poly1305 (RFC 8439) under the nonce its configuration gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChaCha20Poly1305 {
    pub nonce: Nonce,
}

/// An AEAD's nonce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nonce {
    /// Every byte zero.
    Zero,
}

/// The Poly1305 tag length.
const TAG_BYTES: usize = 16;

impl ChaCha20Poly1305 {
    /// The length of the tag it seals with.
    pub const fn tag_bytes(&self) -> usize {
        TAG_BYTES
    }

    /// `AEAD(key, nonce, aad = empty, buffer)`: encrypts `buffer` in place and returns the tag.
    pub fn seal_in_place(&self, key: &[u8; 32], buffer: &mut [u8]) -> [u8; TAG_BYTES] {
        chacha20poly1305::ChaCha20Poly1305::new(&Key::from(*key))
            .encrypt_inout_detached(&self.nonce(), &[], buffer.into())
            .expect("a slot is far below ChaCha20-Poly1305's length limit")
            .into()
    }

    /// Decrypts `buffer` in place under `key`, with empty aad, when `tag` verifies.
    pub fn open_in_place(
        &self,
        key: &[u8; 32],
        buffer: &mut [u8],
        tag: &[u8],
    ) -> Result<(), Failure> {
        let tag = Tag::try_from(tag).map_err(|_| Failure::InvalidMessage)?;
        chacha20poly1305::ChaCha20Poly1305::new(&Key::from(*key))
            .decrypt_inout_detached(&self.nonce(), &[], buffer.into(), &tag)
            .map_err(|_| Failure::InvalidMessage)
    }

    fn nonce(&self) -> chacha20poly1305::Nonce {
        match self.nonce {
            Nonce::Zero => chacha20poly1305::Nonce::default(),
        }
    }
}

impl Component for ChaCha20Poly1305 {
    const ALGORITHM: &'static str = "ChaCha20Poly1305";

    fn read(configuration: &[(&str, &str)], _: &Components<'_>) -> Option<Self> {
        let [("nonce", "zero")] = configuration else {
            return None;
        };
        Some(Self { nonce: Nonce::Zero })
    }
}

/// Ed25519 (RFC 8032), which takes no configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ed25519;

/// The length of an Ed25519 public key.
pub const PUBLIC_KEY_BYTES: usize = 32;
/// The length of an Ed25519 signature.
pub const SIGNATURE_BYTES: usize = 64;

/// An Ed25519 key pair. Its private key is cleared when it drops.
pub struct KeyPair(ed25519_dalek::SigningKey);

impl KeyPair {
    pub fn public(&self) -> [u8; PUBLIC_KEY_BYTES] {
        self.0.verifying_key().to_bytes()
    }
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeyPair([REDACTED])")
    }
}

impl Ed25519 {
    /// A key pair whose private key is 32 bytes of secure entropy.
    pub fn key_pair(&self, entropy: &mut dyn Entropy) -> Result<KeyPair, Failure> {
        let private = Zeroizing::new(entropy::bytes::<32>(entropy)?);
        Ok(KeyPair(ed25519_dalek::SigningKey::from_bytes(&private)))
    }

    /// `Sign(private, Text(label) ‖ parts…)`.
    pub fn sign(&self, key: &KeyPair, label: &str, parts: &[&[u8]]) -> [u8; SIGNATURE_BYTES] {
        key.0.sign(&signed(label, parts)).to_bytes()
    }

    /// `Verify(public, Text(label) ‖ parts…, signature)`. It holds a signature to RFC 8032's
    /// canonical form and refuses a public key of small order, so one signature verifies under
    /// one key.
    pub fn verifies(
        &self,
        public: &[u8; PUBLIC_KEY_BYTES],
        label: &str,
        parts: &[&[u8]],
        signature: &[u8; SIGNATURE_BYTES],
    ) -> bool {
        let Ok(public) = ed25519_dalek::VerifyingKey::from_bytes(public) else {
            return false;
        };
        let signature = ed25519_dalek::Signature::from_bytes(signature);
        public
            .verify_strict(&signed(label, parts), &signature)
            .is_ok()
    }
}

/// `Text(label) ‖ parts…`, whole: Ed25519 reads what it signs twice.
fn signed(label: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut message = Vec::new();
    encoding::prefixed(&mut message, label.as_bytes()).expect("labels are short");
    for part in parts {
        message.extend_from_slice(part);
    }
    message
}

impl Component for Ed25519 {
    const ALGORITHM: &'static str = "Ed25519";

    fn read(configuration: &[(&str, &str)], _: &Components<'_>) -> Option<Self> {
        configuration.is_empty().then_some(Self)
    }
}

/// X25519 (RFC 7748), which takes no configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct X25519;

/// An X25519 key pair. Its private key is cleared when it drops.
pub struct AgreementKey {
    private: Zeroizing<[u8; 32]>,
    public: [u8; PUBLIC_KEY_BYTES],
}

impl AgreementKey {
    pub fn public(&self) -> &[u8; PUBLIC_KEY_BYTES] {
        &self.public
    }
}

impl fmt::Debug for AgreementKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AgreementKey([REDACTED])")
    }
}

impl X25519 {
    /// A key pair whose private key is 32 bytes of secure entropy.
    pub fn key_pair(&self, entropy: &mut dyn Entropy) -> Result<AgreementKey, Failure> {
        let private = Zeroizing::new(entropy::bytes::<32>(entropy)?);
        Ok(self.key_pair_of(private))
    }

    fn key_pair_of(&self, private: Zeroizing<[u8; 32]>) -> AgreementKey {
        AgreementKey {
            public: MontgomeryPoint::mul_base_clamped(*private).to_bytes(),
            private,
        }
    }

    /// `Agree(private, public)`, which fails when the result is all zero: such a `public`
    /// gives every private key the same result.
    pub fn agree(
        &self,
        key: &AgreementKey,
        public: &[u8; PUBLIC_KEY_BYTES],
    ) -> Option<Zeroizing<[u8; 32]>> {
        let agreed = Zeroizing::new(
            MontgomeryPoint(*public)
                .mul_clamped(*key.private)
                .to_bytes(),
        );
        (*agreed != [0; 32]).then_some(agreed)
    }
}

impl Component for X25519 {
    const ALGORITHM: &'static str = "X25519";

    fn read(configuration: &[(&str, &str)], _: &Components<'_>) -> Option<Self> {
        configuration.is_empty().then_some(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entropy::testing::Seeded;

    #[test]
    fn a_signature_verifies_only_under_its_key_label_and_message() {
        let (mut entropy, ed25519) = (Seeded(1), Ed25519);
        let key = ed25519.key_pair(&mut entropy).unwrap();
        let other = ed25519.key_pair(&mut entropy).unwrap();
        let signature = ed25519.sign(&key, "label", &[b"one", b"two"]);
        let verifies = |public: &[u8; 32], label, parts: &[&[u8]], signature: &[u8; 64]| {
            ed25519.verifies(public, label, parts, signature)
        };

        assert!(verifies(
            &key.public(),
            "label",
            &[b"one", b"two"],
            &signature
        ));
        assert!(!verifies(
            &other.public(),
            "label",
            &[b"one", b"two"],
            &signature
        ));
        assert!(!verifies(
            &key.public(),
            "other",
            &[b"one", b"two"],
            &signature
        ));
        assert!(!verifies(
            &key.public(),
            "label",
            &[b"one", b"twp"],
            &signature
        ));
        let mut tampered = signature;
        tampered[5] ^= 1;
        assert!(!verifies(
            &key.public(),
            "label",
            &[b"one", b"two"],
            &tampered
        ));
        // A public key that is no point of the curve.
        assert!(!verifies(
            &[0xff; 32],
            "label",
            &[b"one", b"two"],
            &signature
        ));
    }

    /// RFC 7748, section 6.1.
    #[test]
    fn x25519_matches_its_published_vector() {
        let hex = |text: &str| -> [u8; 32] {
            encoding::parse_hex(text.as_bytes()).unwrap()[..]
                .try_into()
                .unwrap()
        };
        let key = |private: &str| X25519.key_pair_of(Zeroizing::new(hex(private)));
        let alice = key("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob = key("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        assert_eq!(
            *alice.public(),
            hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
        );
        assert_eq!(
            *bob.public(),
            hex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")
        );
        let agreed = hex("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(*X25519.agree(&alice, bob.public()).unwrap(), agreed);
        assert_eq!(*X25519.agree(&bob, alice.public()).unwrap(), agreed);
        // A public key of small order agrees on nothing.
        assert!(X25519.agree(&alice, &[0; 32]).is_none());
    }

    /// RFC 8032, section 7.1, test 2: a one-byte message.
    #[test]
    fn ed25519_matches_its_published_vector() {
        let hex = |text: &str| encoding::parse_hex(text.as_bytes()).unwrap();
        let private = hex("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb");
        let public = hex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let signature = hex(concat!(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da",
            "085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
        ));
        let key = KeyPair(ed25519_dalek::SigningKey::from_bytes(
            private[..].try_into().unwrap(),
        ));
        assert_eq!(key.public()[..], public[..]);
        assert_eq!(key.0.sign(&[0x72]).to_bytes()[..], signature[..]);
    }
}
