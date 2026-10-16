//! Step 4's window: a key shared over a grid of rounds and Dropspots, and the addresses it
//! seals.

use alloc::vec::Vec;
use core::{fmt, net::SocketAddr};

use curve25519_dalek::Scalar;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    crypto,
    encoding::{self, label},
    entropy::Entropy,
    failure::Failure,
    knock::{KnockKey, Pin},
    parameters::Parameters,
    shamir::Polynomial,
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

/// A window the pitcher keeps: its shares, key, and addresses.
pub struct Window {
    w: u64,
    first: u64,
    width: Polynomial,
    length: Polynomial,
    key: WindowKey,
    knock_key: KnockKey,
    sealed_addresses: Vec<u8>,
    last_witnessed_ms: Option<i64>,
    answered: bool,
}

impl Window {
    /// `open_window(w, addresses)`: draws the width and length polynomials and seals `addresses`.
    pub fn open(
        w: u64,
        parameters: &Parameters,
        addresses: &[SocketAddr],
        entropy: &mut dyn Entropy,
    ) -> Result<Self, Failure> {
        let first = (w + 1)
            .checked_sub(parameters.window_rounds)
            .ok_or(Failure::InvalidState)?;
        let width = Polynomial::random(parameters.quorum_dropspot_count - 1, entropy)?;
        let length = Polynomial::random(parameters.round_quorum_count - 1, entropy)?;
        let key = WindowKey(width.at(0) + length.at(0));
        let sealed_addresses = key.seal_addresses(addresses, parameters.dial_address_limit)?;
        Ok(Self {
            w,
            first,
            width,
            length,
            knock_key: KnockKey::new(&key),
            key,
            sealed_addresses,
            last_witnessed_ms: None,
            answered: false,
        })
    }

    /// The window number: its last round.
    pub fn number(&self) -> u64 {
        self.w
    }

    /// Its first round, `w - window_rounds + 1`.
    pub fn first(&self) -> u64 {
        self.first
    }

    pub fn covers(&self, r: u64) -> bool {
        self.first <= r && r <= self.w
    }

    pub fn key(&self) -> &WindowKey {
        &self.key
    }

    pub fn sealed_addresses(&self) -> &[u8] {
        &self.sealed_addresses
    }

    /// `width(y + 1)`, the share for Dropspot index `y`.
    pub fn width_share(&self, y: u16) -> Scalar {
        self.width.at(u64::from(y) + 1)
    }

    /// `length(r - first + 1)`, the share for round `r`.
    pub fn length_share(&self, r: u64) -> Scalar {
        self.length.at(r - self.first + 1)
    }

    /// Records the witnessed time of round `r`; the window's last round fixes how long it lives.
    pub fn witness(&mut self, r: u64, witnessed_ms: i64) {
        if r == self.w {
            self.last_witnessed_ms = Some(witnessed_ms);
        }
    }

    /// Whether the window answers knocks at `now_ms`: from its first round until
    /// `knock_lifetime_ms` after the witnessed time of its last.
    pub fn is_live(&self, now_ms: i64, knock_lifetime_ms: u64) -> bool {
        self.ends_ms(knock_lifetime_ms)
            .is_none_or(|ends| now_ms < ends)
    }

    /// When the window stops being live, once its last round has been emitted.
    pub fn ends_ms(&self, knock_lifetime_ms: u64) -> Option<i64> {
        let lifetime = i64::try_from(knock_lifetime_ms).unwrap_or(i64::MAX);
        self.last_witnessed_ms
            .map(|last| last.saturating_add(lifetime))
    }

    /// Step 10's `answer` for this window: `None` when `datagram` is not a knock under its key,
    /// and otherwise the catcher's pin, unless the window has already answered a knock.
    pub fn answer(&mut self, datagram: &[u8]) -> Option<Result<(Pin, KnockKey), Failure>> {
        let pin_c = self.knock_key.open_knock(datagram)?;
        if self.answered {
            return Some(Err(Failure::KnockRejected));
        }
        self.answered = true;
        Some(Ok((pin_c, self.knock_key.clone())))
    }
}

impl fmt::Debug for Window {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Window")
            .field("w", &self.w)
            .field("first", &self.first)
            .field("answered", &self.answered)
            .finish_non_exhaustive()
    }
}
