//! The byte formats of `spec/encoding.md`: fixed-width integers, `Prefixed`, `Text`,
//! `Addresses`, `Scalar`, and `Hex`.

use alloc::{string::String, vec::Vec};
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};

use curve25519_dalek::Scalar;
use zeroize::Zeroizing;

use crate::failure::Failure;

/// The labels of the Protocol block's `[protocol.labels]` table.
pub mod label {
    pub const GROUP: &str = "portal.group";
    pub const PITCH_KEY: &str = "portal.pitch.key";
    pub const WINDOW_ADDRESSES: &str = "portal.window.addresses";
    pub const KNOCK_KEY: &str = "portal.knock.key";
    pub const KNOCK: &str = "portal.knock";
    pub const KNOCK_REPLY: &str = "portal.knock.reply";
}

/// The byte length of one encoded address of each family.
const IPV4_ADDRESS_BYTES: usize = 1 + 4 + 2;
const IPV6_ADDRESS_BYTES: usize = 1 + 16 + 2;

/// `U32(|bytes|)`, the prefix of `Prefixed(bytes)` and `Text(bytes)`.
pub fn length_prefix(bytes: &[u8]) -> Result<[u8; 4], Failure> {
    u32::try_from(bytes.len())
        .map(u32::to_be_bytes)
        .map_err(|_| Failure::InvalidMessage)
}

/// `Prefixed(bytes)`.
pub fn prefixed(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Failure> {
    out.extend_from_slice(&length_prefix(bytes)?);
    out.extend_from_slice(bytes);
    Ok(())
}

/// `Hex(bytes)`, written into exactly the capacity it needs so it never reallocates.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    hex
}

/// The bytes a `Hex` encoding holds, in a buffer cleared when dropped, even on error.
pub fn parse_hex(hex: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let digit = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    let (pairs, []) = hex.as_chunks::<2>() else {
        return None;
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(pairs.len()));
    for [high, low] in pairs {
        bytes.push(digit(*high)? << 4 | digit(*low)?);
    }
    Some(bytes)
}

/// `Scalar(x)`: the 32-byte little-endian encoding.
pub fn scalar(x: &Scalar) -> [u8; 32] {
    x.to_bytes()
}

/// The scalar a canonical `Scalar` encoding holds; values at or above ℓ are rejected.
pub fn parse_scalar(bytes: [u8; 32]) -> Result<Scalar, Failure> {
    Option::from(Scalar::from_canonical_bytes(bytes)).ok_or(Failure::InvalidMessage)
}

/// The most bytes `Addresses` takes for `limit` addresses.
pub fn max_addresses_bytes(limit: u8) -> usize {
    1 + usize::from(limit) * IPV6_ADDRESS_BYTES
}

/// The fewest bytes `Addresses` takes.
pub const MIN_ADDRESSES_BYTES: usize = 1 + IPV4_ADDRESS_BYTES;

/// Checks that `addresses` have one representation each and fit the community's limit.
pub fn check_addresses(addresses: &[SocketAddr], limit: u8) -> Result<(), Failure> {
    if addresses.is_empty() || addresses.len() > usize::from(limit) {
        return Err(Failure::InvalidMessage);
    }
    for (index, address) in addresses.iter().enumerate() {
        let canonical = address.port() != 0
            && match address {
                SocketAddr::V4(_) => true,
                SocketAddr::V6(v6) => {
                    v6.scope_id() == 0 && v6.flowinfo() == 0 && v6.ip().to_ipv4_mapped().is_none()
                }
            };
        if !canonical || addresses[..index].contains(address) {
            return Err(Failure::InvalidMessage);
        }
    }
    Ok(())
}

/// `Addresses(addresses)`.
pub fn addresses(addresses: &[SocketAddr], limit: u8) -> Result<Vec<u8>, Failure> {
    check_addresses(addresses, limit)?;
    let mut out = Vec::with_capacity(max_addresses_bytes(limit));
    out.push(addresses.len() as u8);
    for address in addresses {
        match address.ip() {
            IpAddr::V4(ip) => {
                out.push(4);
                out.extend_from_slice(&ip.octets());
            }
            IpAddr::V6(ip) => {
                out.push(6);
                out.extend_from_slice(&ip.octets());
            }
        }
        out.extend_from_slice(&address.port().to_be_bytes());
    }
    Ok(out)
}

/// The addresses an `Addresses` encoding holds, consuming all of `bytes`.
pub fn parse_addresses(bytes: &[u8], limit: u8) -> Result<Vec<SocketAddr>, Failure> {
    let mut reader = Reader::new(bytes);
    let count = reader.u8()?;
    let mut addresses = Vec::with_capacity(usize::from(count.min(limit)));
    for _ in 0..count {
        let ip = match reader.u8()? {
            4 => IpAddr::V4(Ipv4Addr::from(reader.array::<4>()?)),
            6 => IpAddr::V6(Ipv6Addr::from(reader.array::<16>()?)),
            _ => return Err(Failure::InvalidMessage),
        };
        let port = reader.u16()?;
        addresses.push(match ip {
            IpAddr::V4(ip) => SocketAddr::V4(SocketAddrV4::new(ip, port)),
            IpAddr::V6(ip) => SocketAddr::V6(SocketAddrV6::new(ip, port, 0, 0)),
        });
    }
    reader.finish()?;
    check_addresses(&addresses, limit)?;
    Ok(addresses)
}

/// Reads a byte string front to back; every read fails with `InvalidMessage` past its end.
pub struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    pub fn take(&mut self, length: usize) -> Result<&'a [u8], Failure> {
        let (taken, rest) = self
            .bytes
            .split_at_checked(length)
            .ok_or(Failure::InvalidMessage)?;
        self.bytes = rest;
        Ok(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Failure> {
        Ok(self.take(N)?.try_into().expect("take returns N bytes"))
    }

    pub fn u8(&mut self) -> Result<u8, Failure> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16, Failure> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> Result<u32, Failure> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub fn u64(&mut self) -> Result<u64, Failure> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    pub fn i64(&mut self) -> Result<i64, Failure> {
        Ok(i64::from_be_bytes(self.array()?))
    }

    /// The bytes of a `Prefixed`.
    pub fn prefixed(&mut self) -> Result<&'a [u8], Failure> {
        let length = usize::try_from(self.u32()?).map_err(|_| Failure::InvalidMessage)?;
        self.take(length)
    }

    /// The bytes not yet read.
    pub fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    /// Fails unless every byte has been read.
    pub fn finish(&self) -> Result<(), Failure> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(Failure::InvalidMessage)
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    fn v4(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn addresses_round_trip() {
        let list = vec![
            v4("192.0.2.7:443"),
            "[2001:db8::1]:8443".parse().unwrap(),
            v4("198.51.100.4:1"),
        ];
        let bytes = addresses(&list, 8).unwrap();
        assert_eq!(bytes.len(), 1 + 7 + 19 + 7);
        assert_eq!(parse_addresses(&bytes, 8).unwrap(), list);
        assert!(bytes.len() <= max_addresses_bytes(3));
    }

    #[test]
    fn addresses_have_one_representation() {
        let mapped: SocketAddr = "[::ffff:192.0.2.7]:443".parse().unwrap();
        let scoped = SocketAddr::V6(SocketAddrV6::new("fe80::1".parse().unwrap(), 443, 0, 3));
        for list in [
            vec![],
            vec![v4("192.0.2.7:0")],
            vec![mapped],
            vec![scoped],
            vec![v4("192.0.2.7:443"), v4("192.0.2.7:443")],
            vec![v4("192.0.2.7:443"), v4("192.0.2.8:443")],
        ] {
            assert_eq!(
                addresses(&list, 1),
                Err(Failure::InvalidMessage),
                "{list:?}"
            );
        }
    }

    #[test]
    fn address_parsing_rejects_anything_but_the_schema() {
        let bytes = addresses(&[v4("192.0.2.7:443")], 2).unwrap();
        let mut trailing = bytes.clone();
        trailing.push(0);
        let mut family = bytes.clone();
        family[1] = 5;
        let mut zero_port = bytes.clone();
        zero_port[6..8].copy_from_slice(&[0, 0]);
        let mut over_limit = addresses(&[v4("192.0.2.7:443"), v4("192.0.2.8:443")], 2).unwrap();
        for variant in [
            trailing,
            bytes[..bytes.len() - 1].to_vec(),
            family,
            zero_port,
            vec![0],
        ] {
            assert_eq!(parse_addresses(&variant, 2), Err(Failure::InvalidMessage));
        }
        assert_eq!(
            parse_addresses(&over_limit, 1),
            Err(Failure::InvalidMessage)
        );
        over_limit[0] = 3;
        assert_eq!(
            parse_addresses(&over_limit, 8),
            Err(Failure::InvalidMessage)
        );
    }

    #[test]
    fn scalars_are_canonical() {
        let x = Scalar::from(7u64);
        assert_eq!(parse_scalar(scalar(&x)), Ok(x));
        // ℓ itself, little-endian, is the smallest non-canonical encoding.
        let order = [
            0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9,
            0xde, 0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
        ];
        assert_eq!(parse_scalar(order), Err(Failure::InvalidMessage));
        assert_eq!(parse_scalar([0xff; 32]), Err(Failure::InvalidMessage));
    }
}
