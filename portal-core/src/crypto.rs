//! The hash, MAC, and AEAD components a Protocol block composes, each its own type with the
//! configuration it needs.

use chacha20poly1305::{AeadInOut, Key, KeyInit, Tag};
use hmac::Mac;
use zeroize::Zeroizing;

use crate::{
    encoding,
    failure::Failure,
    manifest::{Component, Components},
};

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// SHA-256 (FIPS 180-4), which takes no configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sha256;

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

impl Component for ChaCha20Poly1305 {
    const ALGORITHM: &'static str = "ChaCha20Poly1305";

    fn read(configuration: &[(&str, &str)], _: &Components<'_>) -> Option<Self> {
        let [("nonce", "zero")] = configuration else {
            return None;
        };
        Some(Self { nonce: Nonce::Zero })
    }
}

/// The Poly1305 tag length.
pub const TAG_BYTES: usize = 16;

/// `HMAC-SHA256(key, Text(label) ‖ parts…)`.
pub fn hmac(key: &[u8], label: &str, parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(mac(key, label, parts).finalize().into_bytes().into())
}

/// Whether `tag` is `HMAC-SHA256(key, Text(label) ‖ parts…)`, compared in constant time.
pub fn hmac_matches(key: &[u8], label: &str, parts: &[&[u8]], tag: &[u8]) -> bool {
    mac(key, label, parts).verify_slice(tag).is_ok()
}

fn mac(key: &[u8], label: &str, parts: &[&[u8]]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(&encoding::length_prefix(label.as_bytes()).expect("labels are short"));
    mac.update(label.as_bytes());
    for part in parts {
        mac.update(part);
    }
    mac
}

/// Encrypts `buffer` in place under `key` with a zero nonce and empty aad, returning the tag.
pub fn seal_in_place(key: &[u8; 32], buffer: &mut [u8]) -> [u8; TAG_BYTES] {
    let cipher = chacha20poly1305::ChaCha20Poly1305::new(&Key::from(*key));
    cipher
        .encrypt_inout_detached(&chacha20poly1305::Nonce::default(), &[], buffer.into())
        .expect("a slot is far below ChaCha20-Poly1305's length limit")
        .into()
}

/// Decrypts `buffer` in place under `key` with a zero nonce and empty aad when `tag` verifies.
pub fn open_in_place(key: &[u8; 32], buffer: &mut [u8], tag: &[u8]) -> Result<(), Failure> {
    let tag = Tag::try_from(tag).map_err(|_| Failure::InvalidMessage)?;
    chacha20poly1305::ChaCha20Poly1305::new(&Key::from(*key))
        .decrypt_inout_detached(
            &chacha20poly1305::Nonce::default(),
            &[],
            buffer.into(),
            &tag,
        )
        .map_err(|_| Failure::InvalidMessage)
}
