//! Step 10's knock and reply: two datagrams keyed by a window's key that carry the pins of
//! fresh tunnel keys.

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::{
    crypto,
    encoding::{self, label},
    window::WindowKey,
};

/// `SHA256(SubjectPublicKeyInfo)` of a tunnel key.
pub type Pin = [u8; 32];

/// The length of a knock and of a reply.
pub const KNOCK_BYTES: usize = 64;

/// The pin of the tunnel key whose DER `SubjectPublicKeyInfo` is `spki`.
pub fn pin(spki: &[u8]) -> Pin {
    Sha256::digest(spki).into()
}

/// Whether two pins are equal, compared in constant time.
pub fn pins_match(left: &Pin, right: &Pin) -> bool {
    left.ct_eq(right).into()
}

/// `knock_key = HMAC-SHA256(Scalar(key), Text("portal.knock.key"))`.
#[derive(Clone)]
pub struct KnockKey(Zeroizing<[u8; 32]>);

impl KnockKey {
    pub fn new(key: &WindowKey) -> Self {
        let scalar = Zeroizing::new(encoding::scalar(key.scalar()));
        Self(crypto::hmac(&*scalar, label::KNOCK_KEY, &[]))
    }

    /// `pin_c ‖ HMAC-SHA256(knock_key, Text("portal.knock") ‖ pin_c)`.
    pub fn knock(&self, pin_c: &Pin) -> [u8; KNOCK_BYTES] {
        concat(pin_c, &crypto::hmac(&*self.0, label::KNOCK, &[pin_c]))
    }

    /// The catcher's pin when `datagram` is a knock under this key.
    pub fn open_knock(&self, datagram: &[u8]) -> Option<Pin> {
        let (pin_c, tag) = split(datagram)?;
        crypto::hmac_matches(&*self.0, label::KNOCK, &[&pin_c], tag).then_some(pin_c)
    }

    /// `pin_p ‖ HMAC-SHA256(knock_key, Text("portal.knock.reply") ‖ pin_c ‖ pin_p)`.
    pub fn reply(&self, pin_c: &Pin, pin_p: &Pin) -> [u8; KNOCK_BYTES] {
        concat(
            pin_p,
            &crypto::hmac(&*self.0, label::KNOCK_REPLY, &[pin_c, pin_p]),
        )
    }

    /// The pitcher's pin when `datagram` is a reply under this key to the knock for `pin_c`.
    pub fn open_reply(&self, pin_c: &Pin, datagram: &[u8]) -> Option<Pin> {
        let (pin_p, tag) = split(datagram)?;
        crypto::hmac_matches(&*self.0, label::KNOCK_REPLY, &[pin_c, &pin_p], tag).then_some(pin_p)
    }
}

impl core::fmt::Debug for KnockKey {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("KnockKey([REDACTED])")
    }
}

fn concat(pin: &Pin, tag: &[u8; 32]) -> [u8; KNOCK_BYTES] {
    let mut datagram = [0; KNOCK_BYTES];
    datagram[..32].copy_from_slice(pin);
    datagram[32..].copy_from_slice(tag);
    datagram
}

fn split(datagram: &[u8]) -> Option<(Pin, &[u8])> {
    if datagram.len() != KNOCK_BYTES {
        return None;
    }
    let (pin, tag) = datagram.split_at(32);
    Some((pin.try_into().ok()?, tag))
}

#[cfg(test)]
mod tests {
    use curve25519_dalek::Scalar;

    use super::*;

    fn key(value: u64) -> KnockKey {
        KnockKey::new(&WindowKey::from_scalar(Scalar::from(value)))
    }

    #[test]
    fn a_knock_opens_only_under_its_window_key() {
        let pin_c = [7; 32];
        let knock = key(1).knock(&pin_c);
        assert_eq!(key(1).open_knock(&knock), Some(pin_c));
        assert_eq!(key(2).open_knock(&knock), None);

        let mut tampered = knock;
        tampered[3] ^= 1;
        assert_eq!(key(1).open_knock(&tampered), None);
        assert_eq!(key(1).open_knock(&knock[..63]), None);
    }

    #[test]
    fn a_reply_binds_both_pins() {
        let (pin_c, pin_p) = ([7; 32], [9; 32]);
        let reply = key(1).reply(&pin_c, &pin_p);
        assert_eq!(key(1).open_reply(&pin_c, &reply), Some(pin_p));
        assert_eq!(key(1).open_reply(&[8; 32], &reply), None);
        assert_eq!(key(2).open_reply(&pin_c, &reply), None);
        // A knock is not a reply, even under the same key.
        assert_eq!(key(1).open_reply(&pin_c, &key(1).knock(&pin_c)), None);
    }
}
