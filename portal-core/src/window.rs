//! Step 4's window `key`.

use alloc::vec::Vec;
use core::{fmt, net::SocketAddr};

use curve25519_dalek::Scalar;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    encoding::{self, label},
    failure::Failure,
    manifest::Protocol,
    parameters::Parameters,
};

pub struct WindowKey(Scalar);

impl WindowKey {
    pub fn from_scalar(scalar: Scalar) -> Self {
        Self(scalar)
    }

    pub fn scalar(&self) -> &Scalar {
        &self.0
    }

    /// Step 4's `address_key`.
    fn address_key(&self, protocol: &Protocol) -> Zeroizing<[u8; 32]> {
        let scalar = Zeroizing::new(protocol.window_key.field.encode(&self.0));
        protocol
            .address_key
            .mac(&*scalar, label::WINDOW_ADDRESSES, &[])
    }

    /// Step 4's `sealed_addresses` of `addresses`.
    pub fn seal_addresses(
        &self,
        addresses: &[SocketAddr],
        parameters: &Parameters,
    ) -> Result<Vec<u8>, Failure> {
        let protocol = &parameters.protocol;
        let mut sealed = encoding::addresses(addresses, parameters.dial_address_limit)?;
        let tag = protocol
            .addresses
            .seal_in_place(&self.address_key(protocol), &mut sealed);
        sealed.extend_from_slice(&tag);
        Ok(sealed)
    }

    /// The addresses a window's `sealed_addresses` hold, when this is the window's key.
    pub fn open_addresses(
        &self,
        sealed: &[u8],
        parameters: &Parameters,
    ) -> Result<Vec<SocketAddr>, Failure> {
        let protocol = &parameters.protocol;
        let split = sealed
            .len()
            .checked_sub(protocol.addresses.tag_bytes())
            .ok_or(Failure::InvalidMessage)?;
        let (ciphertext, tag) = sealed.split_at(split);
        let mut plaintext = Zeroizing::new(ciphertext.to_vec());
        protocol
            .addresses
            .open_in_place(&self.address_key(protocol), &mut plaintext, tag)?;
        encoding::parse_addresses(&plaintext, parameters.dial_address_limit)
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
