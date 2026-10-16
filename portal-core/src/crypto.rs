//! The two primitives sealing uses: HMAC-SHA256 and ChaCha20-Poly1305 with a zero nonce.

use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, Key, KeyInit, Nonce, Tag};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{encoding, failure::Failure};

type HmacSha256 = Hmac<Sha256>;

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

/// `SHA256(bytes)`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Encrypts `buffer` in place under `key` with a zero nonce and empty aad, returning the tag.
pub fn seal_in_place(key: &[u8; 32], buffer: &mut [u8]) -> [u8; TAG_BYTES] {
    let cipher = ChaCha20Poly1305::new(&Key::from(*key));
    cipher
        .encrypt_inout_detached(&Nonce::default(), &[], buffer.into())
        .expect("a slot is far below ChaCha20-Poly1305's length limit")
        .into()
}

/// Decrypts `buffer` in place under `key` with a zero nonce and empty aad when `tag` verifies.
pub fn open_in_place(key: &[u8; 32], buffer: &mut [u8], tag: &[u8]) -> Result<(), Failure> {
    let tag = Tag::try_from(tag).map_err(|_| Failure::InvalidMessage)?;
    ChaCha20Poly1305::new(&Key::from(*key))
        .decrypt_inout_detached(&Nonce::default(), &[], buffer.into(), &tag)
        .map_err(|_| Failure::InvalidMessage)
}
