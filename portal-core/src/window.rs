//! Step 4's window key: shared over a grid of rounds and Dropspots, it seals the addresses
//! where the pitcher accepts knocks.

use alloc::vec::Vec;
use core::{fmt, net::SocketAddr};

use curve25519_dalek::Scalar;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    crypto,
    encoding::{self, label},
    failure::Failure,
};

/// A window's `key`, its `knock_material`.
pub struct WindowKey(Scalar);

impl WindowKey {
    pub fn from_scalar(scalar: Scalar) -> Self {
        Self(scalar)
    }

    pub fn scalar(&self) -> &Scalar {
        &self.0
    }

    /// `address_key = HMAC-SHA256(Scalar(key), Text("portal.window.addresses"))`.
    fn address_key(&self) -> Zeroizing<[u8; 32]> {
        let scalar = Zeroizing::new(encoding::scalar(&self.0));
        crypto::hmac(&*scalar, label::WINDOW_ADDRESSES, &[])
    }

    /// Seals `Addresses(addresses)` under this key's `address_key`.
    pub fn seal_addresses(&self, addresses: &[SocketAddr], limit: u8) -> Result<Vec<u8>, Failure> {
        let mut sealed = encoding::addresses(addresses, limit)?;
        let tag = crypto::seal_in_place(&self.address_key(), &mut sealed);
        sealed.extend_from_slice(&tag);
        Ok(sealed)
    }

    /// The addresses a window's `sealed_addresses` hold, when this is the window's key.
    pub fn open_addresses(&self, sealed: &[u8], limit: u8) -> Result<Vec<SocketAddr>, Failure> {
        let split = sealed
            .len()
            .checked_sub(crypto::TAG_BYTES)
            .ok_or(Failure::InvalidMessage)?;
        let (ciphertext, tag) = sealed.split_at(split);
        let mut plaintext = Zeroizing::new(ciphertext.to_vec());
        crypto::open_in_place(&self.address_key(), &mut plaintext, tag)?;
        encoding::parse_addresses(&plaintext, limit)
    }
}

impl Drop for WindowKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for WindowKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WindowKey([REDACTED])")
    }
}
