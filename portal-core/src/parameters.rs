// SPDX-License-Identifier: BUSL-1.1
//! The core parameters and the composition, read from a manifest.

use crate::manifest::{Manifest, Protocol, Quorum};

/// A field documented by one letter has that symbol in `spec/formalism.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameters {
    /// N.
    pub dropspot_count: u64,
    /// M.
    pub slots_per_dropspot: u64,
    /// S.
    pub slot_size_bytes: usize,
    /// W.
    pub dropspots_written_per_round: u64,
    /// R.
    pub dropspots_read_per_poll: u64,
    /// G.
    pub window_rounds: u64,
    /// Q.
    pub quorum_dropspot_count: u64,
    /// K.
    pub round_quorum_count: u64,
    /// T.
    pub round_period_ms: u64,
    /// E.
    pub knock_lifetime_ms: u64,
    pub dial_address_limit: u8,
    /// The component that fills each role.
    pub protocol: Protocol,
}

impl Parameters {
    pub fn of(manifest: &Manifest) -> Self {
        let community = &manifest.settings().community;
        let dropspot_count = manifest.settings().dropspots.len() as u64;
        Self {
            dropspot_count,
            slots_per_dropspot: community.slots_per_dropspot,
            slot_size_bytes: usize::try_from(community.slot_size_bytes)
                .expect("slot_size_bytes is at most 65536"),
            dropspots_written_per_round: community.dropspots_written_per_round,
            dropspots_read_per_poll: community.dropspots_read_per_poll,
            window_rounds: community.window_rounds,
            quorum_dropspot_count: quorum_count(community.quorum, dropspot_count),
            round_quorum_count: quorum_count(community.round_quorum, community.window_rounds),
            round_period_ms: community.round_period_ms,
            knock_lifetime_ms: community.knock_lifetime_ms,
            dial_address_limit: community.dial_address_limit,
            protocol: *manifest.protocol(),
        }
    }

    /// The most `round_data` one pitch holds.
    pub fn round_data_capacity(&self) -> usize {
        self.slot_size_bytes - crate::pitch::SALT_BYTES - self.protocol.pitch.tag_bytes()
    }
}

fn quorum_count(quorum: Quorum, total: u64) -> u64 {
    let scaled = u128::from(quorum.numerator) * u128::from(total);
    u64::try_from(scaled.div_ceil(u128::from(quorum.denominator)))
        .expect("a quorum count is at most its total")
}
