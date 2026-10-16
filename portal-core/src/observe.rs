//! Step 9: counting opened pitches toward their windows until a window's key can be rebuilt.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};
use core::{fmt, net::SocketAddr};

use curve25519_dalek::Scalar;

use crate::{
    parameters::Parameters,
    pitch::{Pitch, WindowShare},
    shamir,
    window::WindowKey,
};

/// An observed window: where its pitcher accepts knocks, and the key that proves the catcher
/// took it in.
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
            // Distinct Dropspots give width shares at y + 1, distinct rounds length shares at
            // r - first + 1; a second pitch from one of either adds nothing.
            let mut widths = BTreeMap::new();
            let mut lengths = BTreeMap::new();
            for pitch in opened.clone() {
                if pitch.data.publication_id != publication_id {
                    continue;
                }
                if let Some(carried) = carried(pitch, share.w) {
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
            let key = WindowKey::from_scalar(
                interpolate(widths, quorum) + interpolate(lengths, round_quorum),
            );
            if let Ok(addresses) =
                key.open_addresses(&share.sealed_addresses, self.parameters.dial_address_limit)
            {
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

/// The share `pitch` carries for window `w`, if its round is one `w` covers.
fn carried(pitch: &Pitch, w: u64) -> Option<&WindowShare> {
    pitch.data.shares.iter().find(|share| share.w == w)
}

fn interpolate(points: BTreeMap<u64, Scalar>, count: usize) -> Scalar {
    let points: Vec<(u64, Scalar)> = points.into_iter().take(count).collect();
    shamir::interpolate_at_zero(&points)
}
