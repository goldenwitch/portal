//! The core parameters discovery uses, read from a manifest.

use crate::{crypto::TAG_BYTES, encoding, manifest::Manifest};

/// The settings discovery reads, with the quorum counts computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameters {
    /// N, the Dropspots in the community's list.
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
}

impl Parameters {
    pub fn of(manifest: &Manifest) -> Self {
        let community = &manifest.settings().community;
        Self {
            dropspot_count: manifest.dropspot_count() as u64,
            slots_per_dropspot: community.slots_per_dropspot,
            slot_size_bytes: usize::try_from(community.slot_size_bytes)
                .expect("slot_size_bytes is at most 65536"),
            dropspots_written_per_round: community.dropspots_written_per_round,
            dropspots_read_per_poll: community.dropspots_read_per_poll,
            window_rounds: community.window_rounds,
            quorum_dropspot_count: manifest.quorum_dropspot_count(),
            round_quorum_count: manifest.round_quorum_count(),
            round_period_ms: community.round_period_ms,
            knock_lifetime_ms: community.knock_lifetime_ms,
            dial_address_limit: community.dial_address_limit,
        }
    }

    /// The most `round_data` one pitch holds: `slot_size_bytes - 48`.
    pub fn round_data_capacity(&self) -> usize {
        self.slot_size_bytes - crate::pitch::SALT_BYTES - TAG_BYTES
    }

    /// The most sealed-address bytes one window share carries.
    pub fn max_sealed_addresses_bytes(&self) -> usize {
        encoding::max_addresses_bytes(self.dial_address_limit) + TAG_BYTES
    }

    /// The most windows a publication keeps live at once:
    /// `window_rounds + floor(knock_lifetime_ms / round_period_ms)`.
    pub fn live_windows(&self) -> u64 {
        self.window_rounds
            .saturating_add(self.knock_lifetime_ms / self.round_period_ms)
    }
}
