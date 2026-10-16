//! Secure entropy, which the platform supplies, and the uniform choices drawn from it.

use alloc::{collections::BTreeSet, vec::Vec};

use crate::failure::Failure;

/// A source of secure entropy.
pub trait Entropy {
    /// Fills `bytes` from secure entropy, or fails without filling them.
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyUnavailable>;
}

/// The platform could not supply secure entropy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntropyUnavailable;

impl From<EntropyUnavailable> for Failure {
    fn from(_: EntropyUnavailable) -> Self {
        Self::InvalidState
    }
}

/// `N` bytes of secure entropy.
pub fn bytes<const N: usize>(entropy: &mut dyn Entropy) -> Result<[u8; N], EntropyUnavailable> {
    let mut bytes = [0; N];
    entropy.fill(&mut bytes)?;
    Ok(bytes)
}

/// An integer drawn uniformly from `0..bound`, by rejection sampling.
pub fn below(entropy: &mut dyn Entropy, bound: u64) -> Result<u64, EntropyUnavailable> {
    assert!(bound > 0, "a uniform choice needs a nonempty range");
    // The largest multiple of `bound` that fits in a u64 sets which draws are kept.
    let rejected = u64::MAX - u64::MAX % bound;
    loop {
        let draw = u64::from_be_bytes(bytes(entropy)?);
        if draw < rejected {
            return Ok(draw % bound);
        }
    }
}

/// `count` distinct integers drawn uniformly from `0..bound`, in increasing order.
pub fn distinct_below(
    entropy: &mut dyn Entropy,
    bound: u64,
    count: u64,
) -> Result<Vec<u64>, EntropyUnavailable> {
    assert!(
        count <= bound,
        "cannot draw more distinct values than the range holds"
    );
    // Floyd's algorithm: every subset of `count` values is equally likely.
    let mut chosen = BTreeSet::new();
    for top in bound - count..bound {
        let draw = below(entropy, top + 1)?;
        if !chosen.insert(draw) {
            chosen.insert(top);
        }
    }
    Ok(chosen.into_iter().collect())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::{Entropy, EntropyUnavailable};

    /// A deterministic stream for tests: SplitMix64 from a seed.
    pub struct Seeded(pub u64);

    impl Entropy for Seeded {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyUnavailable> {
            for chunk in bytes.chunks_mut(8) {
                self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = self.0;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                chunk.copy_from_slice(&z.to_be_bytes()[..chunk.len()]);
            }
            Ok(())
        }
    }

    /// A platform whose entropy has failed.
    pub struct Failed;

    impl Entropy for Failed {
        fn fill(&mut self, _bytes: &mut [u8]) -> Result<(), EntropyUnavailable> {
            Err(EntropyUnavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::Seeded, *};

    #[test]
    fn distinct_choices_are_distinct_and_in_range() {
        let mut entropy = Seeded(7);
        for _ in 0..200 {
            let chosen = distinct_below(&mut entropy, 16, 5).unwrap();
            assert_eq!(chosen.len(), 5);
            assert!(chosen.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(chosen.iter().all(|value| *value < 16));
        }
        assert_eq!(distinct_below(&mut entropy, 4, 4).unwrap(), [0, 1, 2, 3]);
    }

    #[test]
    fn every_value_is_chosen() {
        let mut entropy = Seeded(11);
        let mut counts = [0u32; 16];
        for _ in 0..16_000 {
            for value in distinct_below(&mut entropy, 16, 3).unwrap() {
                counts[value as usize] += 1;
            }
        }
        // Each value expects 3000 draws; a uniform choice stays well within 15%.
        assert!(
            counts.iter().all(|count| (2550..3450).contains(count)),
            "{counts:?}"
        );
    }
}
