//! The sharing components a Protocol block composes: Shamir sharing, over the Ed25519 scalar
//! field. Each is its own type, with the configuration it needs and the operation it provides.

use alloc::vec::Vec;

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
    /// A random polynomial of `degree`, its coefficients drawn as in Step 4.
    pub fn polynomial(
        &self,
        degree: u64,
        entropy: &mut dyn Entropy,
    ) -> Result<Polynomial, Failure> {
        let mut coefficients = Vec::new();
        for _ in 0..=degree {
            // Twice a scalar's width, reduced modulo ℓ: uniform but for a negligible bias, as
            // Step 4 asks of each coefficient.
            let mut wide = entropy::bytes::<64>(entropy)?;
            coefficients.push(Scalar::from_bytes_mod_order_wide(&wide));
            wide.zeroize();
        }
        Ok(Polynomial { coefficients })
    }

    /// The value at 0 of the polynomial through `points`, whose `x` values are distinct and
    /// nonzero.
    pub fn interpolate_at_zero(&self, points: &[(u64, Scalar)]) -> Scalar {
        let mut value = Scalar::ZERO;
        for (i, (xi, yi)) in points.iter().enumerate() {
            let mut numerator = Scalar::ONE;
            let mut denominator = Scalar::ONE;
            for (j, (xj, _)) in points.iter().enumerate() {
                if i != j {
                    let xj = Scalar::from(*xj);
                    numerator *= xj;
                    denominator *= xj - Scalar::from(*xi);
                }
            }
            value += yi * numerator * denominator.invert();
        }
        value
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

/// A polynomial modulo ℓ whose coefficients are secret.
pub struct Polynomial {
    /// Lowest degree first, so the constant term is the shared secret.
    coefficients: Vec<Scalar>,
}

impl Polynomial {
    /// The value at `x`.
    pub fn at(&self, x: u64) -> Scalar {
        let x = Scalar::from(x);
        self.coefficients
            .iter()
            .rev()
            .fold(Scalar::ZERO, |value, coefficient| value * x + coefficient)
    }
}

impl Drop for Polynomial {
    fn drop(&mut self) {
        self.coefficients.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::entropy::testing::Seeded;

    const SCALARS: Ed25519Scalars = Ed25519Scalars {
        encoding: ScalarEncoding::LittleEndian32,
    };
    const SHAMIR: Shamir = Shamir { field: SCALARS };

    #[test]
    fn any_degree_plus_one_points_rebuild_the_constant_term() {
        let mut entropy = Seeded(3);
        let polynomial = SHAMIR.polynomial(2, &mut entropy).unwrap();
        let secret = polynomial.at(0);
        for xs in [[1, 2, 3], [5, 9, 16], [16, 2, 7]] {
            let points: Vec<_> = xs.iter().map(|x| (*x, polynomial.at(*x))).collect();
            assert_eq!(SHAMIR.interpolate_at_zero(&points), secret);
        }
        let more: Vec<_> = (1..=6).map(|x| (x, polynomial.at(x))).collect();
        assert_eq!(SHAMIR.interpolate_at_zero(&more), secret);
    }

    #[test]
    fn fewer_points_do_not_rebuild_it() {
        let mut entropy = Seeded(4);
        let polynomial = SHAMIR.polynomial(2, &mut entropy).unwrap();
        let points = vec![(1, polynomial.at(1)), (2, polynomial.at(2))];
        assert_ne!(SHAMIR.interpolate_at_zero(&points), polynomial.at(0));
    }

    #[test]
    fn a_constant_polynomial_is_its_secret_everywhere() {
        let mut entropy = Seeded(5);
        let polynomial = SHAMIR.polynomial(0, &mut entropy).unwrap();
        assert_eq!(polynomial.at(9), polynomial.at(0));
        assert_eq!(
            SHAMIR.interpolate_at_zero(&[(4, polynomial.at(4))]),
            polynomial.at(0)
        );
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
