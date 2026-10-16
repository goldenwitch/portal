//! Steps 5 and 8: sealing a round's contents into a pitch bound to one Dropspot index, and
//! opening a slot under the index it was read from.

use alloc::vec::Vec;
use core::{fmt, ops::RangeInclusive};

use curve25519_dalek::Scalar;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    crypto,
    encoding::{self, Reader, label},
    failure::Failure,
    parameters::Parameters,
};

/// The salt that opens every pitch.
pub const SALT_BYTES: usize = 32;

/// One window's share in a pitch: its width share for the pitch's Dropspot, its length share
/// for the pitch's round, and its sealed addresses.
#[derive(Clone, PartialEq, Eq)]
pub struct WindowShare {
    pub w: u64,
    pub width: Scalar,
    pub length: Scalar,
    pub sealed_addresses: Vec<u8>,
}

/// A pitch's `round_data`.
#[derive(Clone, PartialEq, Eq)]
pub struct RoundData {
    pub publication_id: [u8; 32],
    pub r: u64,
    pub witnessed_ms: i64,
    /// One share for each window that covers `r`, in order of `w`.
    pub shares: Vec<WindowShare>,
}

/// An opened pitch: its contents and the index it was read from.
#[derive(Clone, PartialEq, Eq)]
pub struct Pitch {
    pub y: u16,
    pub data: RoundData,
}

/// The windows that cover round `r`: `max(r, window_rounds - 1)` through
/// `r + window_rounds - 1`, or `None` past the last round a publication may emit.
pub fn covering_windows(r: u64, window_rounds: u64) -> Option<RangeInclusive<u64>> {
    let last = r.checked_add(window_rounds - 1)?;
    Some(r.max(window_rounds - 1)..=last)
}

impl RoundData {
    /// `publication_id ‖ U64(r) ‖ I64(witnessed_ms) ‖ window_share…`.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let mut out = Zeroizing::new(Vec::new());
        out.extend_from_slice(&self.publication_id);
        out.extend_from_slice(&self.r.to_be_bytes());
        out.extend_from_slice(&self.witnessed_ms.to_be_bytes());
        for share in &self.shares {
            out.extend_from_slice(&encoding::scalar(&share.width));
            out.extend_from_slice(&encoding::scalar(&share.length));
            encoding::prefixed(&mut out, &share.sealed_addresses)?;
        }
        Ok(out)
    }

    /// Splits `plaintext` as `round_data ‖ zero bytes`, accepting only the schema.
    fn parse(plaintext: &[u8], parameters: &Parameters) -> Result<Self, Failure> {
        let mut reader = Reader::new(plaintext);
        let publication_id = reader.array()?;
        let r = reader.u64()?;
        let witnessed_ms = reader.i64()?;
        let windows =
            covering_windows(r, parameters.window_rounds).ok_or(Failure::InvalidMessage)?;
        let sealed_bytes = encoding::MIN_ADDRESSES_BYTES + crypto::TAG_BYTES
            ..=parameters.max_sealed_addresses_bytes();
        let mut shares = Vec::new();
        for w in windows {
            let width = encoding::parse_scalar(reader.array()?)?;
            let length = encoding::parse_scalar(reader.array()?)?;
            let sealed_addresses = reader.prefixed()?;
            if !sealed_bytes.contains(&sealed_addresses.len()) {
                return Err(Failure::InvalidMessage);
            }
            shares.push(WindowShare {
                w,
                width,
                length,
                sealed_addresses: sealed_addresses.to_vec(),
            });
        }
        if reader.rest().iter().any(|byte| *byte != 0) {
            return Err(Failure::InvalidMessage);
        }
        Ok(Self {
            publication_id,
            r,
            witnessed_ms,
            shares,
        })
    }
}

/// `sealing_key = HMAC-SHA256(group_key, Text("portal.pitch.key") ‖ U16(y) ‖ salt)`.
fn sealing_key(group_key: &[u8; 32], y: u16, salt: &[u8]) -> Zeroizing<[u8; 32]> {
    crypto::hmac(group_key, label::PITCH_KEY, &[&y.to_be_bytes(), salt])
}

/// `salt ‖ ChaCha20-Poly1305(sealing_key, round_data ‖ zero bytes)`, exactly one slot long,
/// or `CapacityExceeded` when the round's contents do not fit in one pitch.
pub fn seal(
    group_key: &[u8; 32],
    y: u16,
    salt: [u8; SALT_BYTES],
    data: &RoundData,
    parameters: &Parameters,
) -> Result<Vec<u8>, Failure> {
    let round_data = data.encode()?;
    if round_data.len() > parameters.round_data_capacity() {
        return Err(Failure::CapacityExceeded);
    }
    let mut pitch = Vec::with_capacity(parameters.slot_size_bytes);
    pitch.extend_from_slice(&salt);
    pitch.extend_from_slice(&round_data);
    pitch.resize(SALT_BYTES + parameters.round_data_capacity(), 0);
    let tag = crypto::seal_in_place(&sealing_key(group_key, y, &salt), &mut pitch[SALT_BYTES..]);
    pitch.extend_from_slice(&tag);
    debug_assert_eq!(pitch.len(), parameters.slot_size_bytes);
    Ok(pitch)
}

/// `open(y, slot)`: the pitch a slot read from Dropspot index `y` holds. Any slot that fails
/// to open or split fails with `InvalidMessage`, whatever it held.
pub fn open(
    group_key: &[u8; 32],
    y: u16,
    slot: &[u8],
    parameters: &Parameters,
) -> Result<Pitch, Failure> {
    if slot.len() != parameters.slot_size_bytes {
        return Err(Failure::InvalidMessage);
    }
    let (salt, sealed) = slot.split_at(SALT_BYTES);
    let (ciphertext, tag) = sealed.split_at(sealed.len() - crypto::TAG_BYTES);
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    crypto::open_in_place(&sealing_key(group_key, y, salt), &mut plaintext, tag)?;
    let data = RoundData::parse(&plaintext, parameters)?;
    Ok(Pitch { y, data })
}

impl Drop for WindowShare {
    fn drop(&mut self) {
        self.width.zeroize();
        self.length.zeroize();
    }
}

impl fmt::Debug for WindowShare {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WindowShare")
            .field("w", &self.w)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for RoundData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoundData")
            .field("r", &self.r)
            .field("shares", &self.shares)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Pitch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pitch")
            .field("y", &self.y)
            .field("data", &self.data)
            .finish()
    }
}
