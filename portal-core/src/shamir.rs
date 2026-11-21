//! The sharing components a Protocol block composes: Shamir sharing, over the Ed25519 scalar
//! field.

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
    /// A random polynomial of `degree`, its coefficients drawn as in Step 4.
    pub fn random(degree: u64, entropy: &mut dyn Entropy) -> Result<Self, Failure> {
        let mut coefficients = Vec::new();
        for _ in 0..=degree {
            // Twice a scalar's width, reduced modulo ℓ: uniform but for a negligible bias, as
            // Step 4 asks of each coefficient.
            let mut wide = entropy::bytes::<64>(entropy)?;
            coefficients.push(Scalar::from_bytes_mod_order_wide(&wide));
            wide.zeroize();
        }
        Ok(Self { coefficients })
    }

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

/// The value at 0 of the polynomial through `points`, whose `x` values are distinct and nonzero.
pub fn interpolate_at_zero(points: &[(u64, Scalar)]) -> Scalar {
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

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::entropy::testing::Seeded;

    #[test]
    fn any_degree_plus_one_points_rebuild_the_constant_term() {
        let mut entropy = Seeded(3);
        let polynomial = Polynomial::random(2, &mut entropy).unwrap();
        let secret = polynomial.at(0);
        for xs in [[1, 2, 3], [5, 9, 16], [16, 2, 7]] {
            let points: Vec<_> = xs.iter().map(|x| (*x, polynomial.at(*x))).collect();
            assert_eq!(interpolate_at_zero(&points), secret);
        }
        let more: Vec<_> = (1..=6).map(|x| (x, polynomial.at(x))).collect();
        assert_eq!(interpolate_at_zero(&more), secret);
    }

    #[test]
    fn fewer_points_do_not_rebuild_it() {
        let mut entropy = Seeded(4);
        let polynomial = Polynomial::random(2, &mut entropy).unwrap();
        let points = vec![(1, polynomial.at(1)), (2, polynomial.at(2))];
        assert_ne!(interpolate_at_zero(&points), polynomial.at(0));
    }

    #[test]
    fn a_constant_polynomial_is_its_secret_everywhere() {
        let mut entropy = Seeded(5);
        let polynomial = Polynomial::random(0, &mut entropy).unwrap();
        assert_eq!(polynomial.at(9), polynomial.at(0));
        assert_eq!(
            interpolate_at_zero(&[(4, polynomial.at(4))]),
            polynomial.at(0)
        );
    }
}
