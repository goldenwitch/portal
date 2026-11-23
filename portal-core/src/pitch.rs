//! Steps 5 and 8: sealing and opening pitches.

use alloc::vec::Vec;
use core::{fmt, ops::RangeInclusive};

use curve25519_dalek::Scalar;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    encoding::{self, Reader},
    failure::Failure,
    parameters::Parameters,
};

/// The Protocol block's `salt_bytes`: the salt each pitch begins with.
pub const SALT_BYTES: usize = 32;

/// The Protocol block's `publication_id_bytes`: the id every pitch of a publication carries.
pub const PUBLICATION_ID_BYTES: usize = 32;

/// Step 5's `window_share` of window `w`.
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pitch {
    pub y: u16,
    pub data: RoundData,
}

/// The windows that cover round `r`, or `None` past the last round a publication may emit.
pub fn covering_windows(r: u64, window_rounds: u64) -> Option<RangeInclusive<u64>> {
    let past = r.checked_add(window_rounds)?;
    Some(r.max(window_rounds - 1)..=past - 1)
}

impl RoundData {
    pub fn encode(&self, parameters: &Parameters) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let scalars = &parameters.protocol.window_key.field;
        let mut out = Zeroizing::new(Vec::new());
        out.extend_from_slice(&self.publication_id);
        out.extend_from_slice(&self.r.to_be_bytes());
        out.extend_from_slice(&self.witnessed_ms.to_be_bytes());
        for share in &self.shares {
            out.extend_from_slice(&scalars.encode(&share.width));
            out.extend_from_slice(&scalars.encode(&share.length));
            encoding::prefixed(&mut out, &share.sealed_addresses)?;
        }
        Ok(out)
    }

    /// Splits `plaintext` as `round_data ‖ padding`.
    fn parse(plaintext: &[u8], parameters: &Parameters) -> Result<Self, Failure> {
        let mut reader = Reader::new(plaintext);
        let publication_id = reader.array()?;
        let r = reader.u64()?;
        let witnessed_ms = reader.i64()?;
        let windows =
            covering_windows(r, parameters.window_rounds).ok_or(Failure::InvalidMessage)?;
        let scalars = &parameters.protocol.window_key.field;
        let tag_bytes = parameters.protocol.addresses.tag_bytes();
        let sealed_bytes = encoding::MIN_ADDRESSES_BYTES + tag_bytes
            ..=encoding::max_addresses_bytes(parameters.dial_address_limit) + tag_bytes;
        let mut shares = Vec::new();
        for w in windows {
            let width = scalars.parse(reader.array()?)?;
            let length = scalars.parse(reader.array()?)?;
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

/// Step 5's `sealing_key`.
fn sealing_key(
    group_key: &[u8; 32],
    y: u16,
    salt: &[u8],
    parameters: &Parameters,
) -> Zeroizing<[u8; 32]> {
    parameters
        .protocol
        .pitch_key
        .mac(group_key, &[&y.to_be_bytes(), salt])
}

/// Step 5's `pitch`, or `CapacityExceeded` when the round's contents do not fit in one.
pub fn seal(
    group_key: &[u8; 32],
    y: u16,
    salt: [u8; SALT_BYTES],
    data: &RoundData,
    parameters: &Parameters,
) -> Result<Vec<u8>, Failure> {
    let round_data = data.encode(parameters)?;
    if round_data.len() > parameters.round_data_capacity() {
        return Err(Failure::CapacityExceeded);
    }
    let mut pitch = Vec::with_capacity(parameters.slot_size_bytes);
    pitch.extend_from_slice(&salt);
    pitch.extend_from_slice(&round_data);
    pitch.resize(SALT_BYTES + parameters.round_data_capacity(), 0);
    let tag = parameters.protocol.pitch.seal_in_place(
        &sealing_key(group_key, y, &salt, parameters),
        &mut pitch[SALT_BYTES..],
    );
    pitch.extend_from_slice(&tag);
    debug_assert_eq!(pitch.len(), parameters.slot_size_bytes);
    Ok(pitch)
}

/// Step 8's `open(y, slot)`. Any slot that fails to open or split fails with `InvalidMessage`.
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
    let aead = &parameters.protocol.pitch;
    let (ciphertext, tag) = sealed.split_at(sealed.len() - aead.tag_bytes());
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    aead.open_in_place(
        &sealing_key(group_key, y, salt, parameters),
        &mut plaintext,
        tag,
    )?;
    let data = RoundData::parse(&plaintext, parameters)?;
    Ok(Pitch { y, data })
}

impl Drop for WindowShare {
    fn drop(&mut self) {
        self.width.zeroize();
        self.length.zeroize();
    }
}

// These two Debugs show only round and window numbers: diagnostics redact opened pitches
// (`spec/trust.md`, error and state contract).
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
