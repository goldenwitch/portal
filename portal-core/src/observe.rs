// SPDX-License-Identifier: BUSL-1.1
//! Step 9: observe and hand off.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};
use core::{fmt, net::SocketAddr};

use curve25519_dalek::Scalar;

use crate::{parameters::Parameters, pitch::Pitch, shamir::Shamir, window::WindowKey};

/// Step 9's discovery.
pub struct Discovery {
    pub publication_id: [u8; 32],
    pub w: u64,
    pub key: WindowKey,
    pub addresses: Vec<SocketAddr>,
}

impl fmt::Debug for Discovery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Discovery")
            .field("w", &self.w)
            .field("addresses", &self.addresses)
            .finish_non_exhaustive()
    }
}

/// The catcher's observation state: which windows it has handed off.
pub struct Observer {
    parameters: Parameters,
    handed_off: BTreeSet<([u8; 32], u64)>,
}

impl Observer {
    pub fn new(parameters: Parameters) -> Self {
        Self {
            parameters,
            handed_off: BTreeSet::new(),
        }
    }

    /// `observe` for one appended `entry`, counting it with every pitch in `opened`, the opened
    /// journal as it now stands. Returns each window this entry completes.
    pub fn observe<'a>(
        &mut self,
        entry: &Pitch,
        opened: impl IntoIterator<Item = &'a Pitch> + Clone,
    ) -> Vec<Discovery> {
        let quorum = self.parameters.quorum_dropspot_count as usize;
        let round_quorum = self.parameters.round_quorum_count as usize;
        let publication_id = entry.data.publication_id;
        let mut discoveries = Vec::new();
        for share in &entry.data.shares {
            if self.handed_off.contains(&(publication_id, share.w)) {
                continue;
            }
            let first = share.w + 1 - self.parameters.window_rounds;
            // A second pitch from one Dropspot or one round adds nothing.
            let mut widths = BTreeMap::new();
            let mut lengths = BTreeMap::new();
            for pitch in opened.clone() {
                if pitch.data.publication_id != publication_id {
                    continue;
                }
                if let Some(carried) = pitch.data.shares.iter().find(|other| other.w == share.w) {
                    widths
                        .entry(u64::from(pitch.y) + 1)
                        .or_insert(carried.width);
                    lengths
                        .entry(pitch.data.r - first + 1)
                        .or_insert(carried.length);
                }
            }
            if widths.len() < quorum || lengths.len() < round_quorum {
                continue;
            }
            let shamir = &self.parameters.protocol.window_key;
            let key = WindowKey::from_scalar(
                rebuild(shamir, widths, quorum) + rebuild(shamir, lengths, round_quorum),
            );
            if let Ok(addresses) = key.open_addresses(&share.sealed_addresses, &self.parameters) {
                self.handed_off.insert((publication_id, share.w));
                discoveries.push(Discovery {
                    publication_id,
                    w: share.w,
                    key,
                    addresses,
                });
            }
        }
        discoveries
    }
}

/// `Rebuild` over the first `threshold` of `shares`, each under its index.
fn rebuild(shamir: &Shamir, shares: BTreeMap<u64, Scalar>, threshold: usize) -> Scalar {
    let shares: Vec<(u64, Scalar)> = shares.into_iter().take(threshold).collect();
    shamir.rebuild(&shares)
}
