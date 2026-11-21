//! The sharing components a Protocol block composes: Shamir sharing, over the Ed25519 scalar
//! field. Each is its own type, with the configuration it needs and the operations it provides.

use alloc::{vec, vec::Vec};

use curve25519_dalek::Scalar;
use zeroize::Zeroize;

use crate::{
    entropy::{self, Entropy},
    failure::Failure,
    manifest::{Component, Components},
};

/// The Ed25519 scalar field (RFC 8032): the integers modulo ℓ, written as its configuration
/// says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ed25519Scalars {
    pub encoding: ScalarEncoding,
}

/// How a scalar is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarEncoding {
    /// 32 bytes, least significant first.
    LittleEndian32,
}

impl Ed25519Scalars {
    /// `Scalar(x)`.
    pub fn encode(&self, x: &Scalar) -> [u8; 32] {
        match self.encoding {
            ScalarEncoding::LittleEndian32 => x.to_bytes(),
        }
    }

    /// The scalar a `Scalar` encoding holds, which is below ℓ.
    pub fn parse(&self, bytes: [u8; 32]) -> Result<Scalar, Failure> {
        match self.encoding {
            ScalarEncoding::LittleEndian32 => {
                Option::from(Scalar::from_canonical_bytes(bytes)).ok_or(Failure::InvalidMessage)
            }
        }
    }

    /// A random scalar: 64 bytes of secure entropy reduced modulo ℓ, which is uniform but for a
    /// negligible bias.
    pub fn random(&self, entropy: &mut dyn Entropy) -> Result<Scalar, Failure> {
        let mut wide = entropy::bytes::<64>(entropy)?;
        let scalar = Scalar::from_bytes_mod_order_wide(&wide);
        wide.zeroize();
        Ok(scalar)
    }
}

impl Component for Ed25519Scalars {
    const ALGORITHM: &'static str = "Ed25519 scalar field";

    fn read(configuration: &[(&str, &str)], _: &Components<'_>) -> Option<Self> {
        let [("encoding", "32-bytes-little-endian")] = configuration else {
            return None;
        };
        Some(Self {
            encoding: ScalarEncoding::LittleEndian32,
        })
    }
}

/// Shamir sharing ("How to Share a Secret", CACM 1979) over the field it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shamir {
    pub field: Ed25519Scalars,
}

impl Shamir {
    /// `Split(secret, threshold)`: a polynomial of degree `threshold - 1` that is `secret` at 0
    /// and whose other coefficients are random scalars. `threshold` is at least 1.
    pub fn split(
        &self,
        secret: &Scalar,
        threshold: u64,
        entropy: &mut dyn Entropy,
    ) -> Result<Sharing, Failure> {
        let mut sharing = Sharing {
            coefficients: vec![*secret],
        };
        for _ in 1..threshold {
            sharing.coefficients.push(self.field.random(entropy)?);
        }
        Ok(sharing)
    }

    /// `Rebuild(shares)`: the secret, by Lagrange interpolation at 0 over a threshold of shares,
    /// each with its index. The indices are distinct.
    pub fn rebuild(&self, shares: &[(u64, Scalar)]) -> Scalar {
        let mut secret = Scalar::ZERO;
        for (i, (xi, yi)) in shares.iter().enumerate() {
            let mut numerator = Scalar::ONE;
            let mut denominator = Scalar::ONE;
            for (j, (xj, _)) in shares.iter().enumerate() {
                if i != j {
                    let xj = Scalar::from(*xj);
                    numerator *= xj;
                    denominator *= xj - Scalar::from(*xi);
                }
            }
            secret += yi * numerator * denominator.invert();
        }
        secret
    }
}

impl Component for Shamir {
    const ALGORITHM: &'static str = "Shamir";

    fn read(configuration: &[(&str, &str)], components: &Components<'_>) -> Option<Self> {
        let [("field", field)] = configuration else {
            return None;
        };
        Some(Self {
            field: components.resolve(field)?,
        })
    }
}

/// What `Shamir::split` returns: a polynomial modulo ℓ whose coefficients are secret.
pub struct Sharing {
    /// Lowest degree first, so the constant term is the shared secret.
    coefficients: Vec<Scalar>,
}

impl Sharing {
    /// `Share(sharing, index)`: the polynomial's value at `index`, which is at least 1.
    pub fn share(&self, index: u64) -> Scalar {
        let x = Scalar::from(index);
        self.coefficients
            .iter()
            .rev()
            .fold(Scalar::ZERO, |value, coefficient| value * x + coefficient)
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.coefficients.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entropy::testing::Seeded;

    const SCALARS: Ed25519Scalars = Ed25519Scalars {
        encoding: ScalarEncoding::LittleEndian32,
    };
    const SHAMIR: Shamir = Shamir { field: SCALARS };

    /// A random secret and its sharing with `threshold`.
    fn split(seed: u64, threshold: u64) -> (Scalar, Sharing) {
        let mut entropy = Seeded(seed);
        let secret = SCALARS.random(&mut entropy).unwrap();
        let sharing = SHAMIR.split(&secret, threshold, &mut entropy).unwrap();
        (secret, sharing)
    }

    fn shares(sharing: &Sharing, indices: &[u64]) -> Vec<(u64, Scalar)> {
        indices
            .iter()
            .map(|index| (*index, sharing.share(*index)))
            .collect()
    }

    #[test]
    fn any_threshold_of_shares_rebuilds_the_secret() {
        let (secret, sharing) = split(3, 3);
        for indices in [[1, 2, 3], [5, 9, 16], [16, 2, 7]] {
            assert_eq!(SHAMIR.rebuild(&shares(&sharing, &indices)), secret);
        }
        assert_eq!(
            SHAMIR.rebuild(&shares(&sharing, &[1, 2, 3, 4, 5, 6])),
            secret
        );
    }

    #[test]
    fn fewer_shares_do_not_rebuild_it() {
        let (secret, sharing) = split(4, 3);
        assert_ne!(SHAMIR.rebuild(&shares(&sharing, &[1, 2])), secret);
    }

    #[test]
    fn a_threshold_of_one_gives_every_index_the_secret() {
        let (secret, sharing) = split(5, 1);
        assert_eq!(sharing.share(9), secret);
        assert_eq!(SHAMIR.rebuild(&shares(&sharing, &[4])), secret);
    }

    #[test]
    fn scalars_are_canonical() {
        let x = Scalar::from(7u64);
        assert_eq!(SCALARS.parse(SCALARS.encode(&x)), Ok(x));
        // ℓ itself, little-endian, is the smallest non-canonical encoding.
        let order = [
            0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9,
            0xde, 0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
        ];
        assert_eq!(SCALARS.parse(order), Err(Failure::InvalidMessage));
        assert_eq!(SCALARS.parse([0xff; 32]), Err(Failure::InvalidMessage));
    }
}
