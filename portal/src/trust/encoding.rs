use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
};

use super::names::{CanonicalName, CanonicalNameError};

// authentication.md §Canonical encoding requires rejecting oversized canonical values before allocation.
pub const MAX_CANONICAL_VALUE_BYTES: usize = 64 * 1024;
pub const RENDEZVOUS_MAGIC: &[u8; 4] = b"PRB2";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodingError {
    LengthOverflow,
    ValueTooLarge { actual: usize, maximum: usize },
    Truncated { needed: usize, remaining: usize },
    TrailingBytes { remaining: usize },
    InvalidUtf8,
    InvalidHex,
}

impl fmt::Display for EncodingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthOverflow => formatter.write_str("canonical length does not fit u32"),
            Self::ValueTooLarge { actual, maximum } => {
                write!(
                    formatter,
                    "canonical value has {actual} bytes; maximum is {maximum}"
                )
            }
            Self::Truncated { needed, remaining } => write!(
                formatter,
                "canonical input is truncated: need {needed} bytes, have {remaining}"
            ),
            Self::TrailingBytes { remaining } => {
                write!(formatter, "canonical input has {remaining} trailing bytes")
            }
            Self::InvalidUtf8 => formatter.write_str("canonical text is not valid UTF-8"),
            Self::InvalidHex => formatter.write_str("hex value must contain lowercase pairs"),
        }
    }
}

impl std::error::Error for EncodingError {}

pub(crate) fn encode_u8(value: u8) -> [u8; 1] {
    [value]
}

pub(crate) fn encode_u16(value: u16) -> [u8; 2] {
    value.to_be_bytes()
}

pub(crate) fn encode_u32(value: u32) -> [u8; 4] {
    value.to_be_bytes()
}

pub(crate) fn encode_u64(value: u64) -> [u8; 8] {
    value.to_be_bytes()
}

pub(crate) fn encode_i64(value: i64) -> [u8; 8] {
    value.to_be_bytes()
}

pub fn encode_v(bytes: &[u8]) -> Result<Vec<u8>, EncodingError> {
    if bytes.len() > MAX_CANONICAL_VALUE_BYTES {
        return Err(EncodingError::ValueTooLarge {
            actual: bytes.len(),
            maximum: MAX_CANONICAL_VALUE_BYTES,
        });
    }
    let length = u32::try_from(bytes.len()).map_err(|_| EncodingError::LengthOverflow)?;
    let mut encoded = Vec::with_capacity(4 + bytes.len());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(bytes);
    Ok(encoded)
}

pub(crate) fn encode_text(text: &str) -> Result<Vec<u8>, EncodingError> {
    encode_v(text.as_bytes())
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

pub fn decode_hex(value: &str) -> Result<Vec<u8>, EncodingError> {
    if !value.len().is_multiple_of(2)
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(EncodingError::InvalidHex);
    }
    Ok(value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let high = match pair[0] {
                b'0'..=b'9' => pair[0] - b'0',
                b'a'..=b'f' => pair[0] - b'a' + 10,
                _ => unreachable!("hex input was validated"),
            };
            let low = match pair[1] {
                b'0'..=b'9' => pair[1] - b'0',
                b'a'..=b'f' => pair[1] - b'a' + 10,
                _ => unreachable!("hex input was validated"),
            };
            (high << 4) | low
        })
        .collect())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_u8(&mut self, value: u8) {
        self.bytes.extend_from_slice(&encode_u8(value));
    }

    pub fn push_u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&encode_u16(value));
    }

    pub fn push_u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&encode_u32(value));
    }

    pub fn push_u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&encode_u64(value));
    }

    pub fn push_i64(&mut self, value: i64) {
        self.bytes.extend_from_slice(&encode_i64(value));
    }

    pub fn push_bytes(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    pub fn push_v(&mut self, bytes: &[u8]) -> Result<(), EncodingError> {
        self.bytes.extend_from_slice(&encode_v(bytes)?);
        Ok(())
    }

    pub fn push_text(&mut self, text: &str) -> Result<(), EncodingError> {
        self.bytes.extend_from_slice(&encode_text(text)?);
        Ok(())
    }

    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

pub struct Parser<'a> {
    input: &'a [u8],
    offset: usize,
}

impl<'a> Parser<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Self { input, offset: 0 }
    }

    pub fn read_u8(&mut self) -> Result<u8, EncodingError> {
        Ok(self.take_bytes(1)?[0])
    }

    pub fn read_u16(&mut self) -> Result<u16, EncodingError> {
        Ok(u16::from_be_bytes(self.take()?))
    }

    pub fn read_u32(&mut self) -> Result<u32, EncodingError> {
        Ok(u32::from_be_bytes(self.take()?))
    }

    pub fn read_u64(&mut self) -> Result<u64, EncodingError> {
        Ok(u64::from_be_bytes(self.take()?))
    }

    pub fn read_i64(&mut self) -> Result<i64, EncodingError> {
        Ok(i64::from_be_bytes(self.take()?))
    }

    pub fn read_bytes(&mut self, length: usize) -> Result<&'a [u8], EncodingError> {
        self.take_bytes(length)
    }

    pub fn read_v(&mut self) -> Result<&'a [u8], EncodingError> {
        self.read_v_with_limit(MAX_CANONICAL_VALUE_BYTES)
    }

    pub fn read_v_with_limit(&mut self, maximum: usize) -> Result<&'a [u8], EncodingError> {
        let length = self.read_u32()? as usize;
        if length > maximum {
            return Err(EncodingError::ValueTooLarge {
                actual: length,
                maximum,
            });
        }
        self.read_bytes(length)
    }

    pub fn read_text(&mut self) -> Result<&'a str, EncodingError> {
        self.read_text_with_limit(MAX_CANONICAL_VALUE_BYTES)
    }

    pub fn read_text_with_limit(&mut self, maximum: usize) -> Result<&'a str, EncodingError> {
        let bytes = self.read_v_with_limit(maximum)?;
        std::str::from_utf8(bytes).map_err(|_| EncodingError::InvalidUtf8)
    }

    pub fn finish(self) -> Result<(), EncodingError> {
        if self.remaining().is_empty() {
            Ok(())
        } else {
            Err(EncodingError::TrailingBytes {
                remaining: self.remaining().len(),
            })
        }
    }

    pub(crate) fn remaining(&self) -> &'a [u8] {
        &self.input[self.offset..]
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], EncodingError> {
        let bytes = self.take_bytes(N)?;
        Ok(bytes.try_into().expect("fixed-size parser slice"))
    }

    fn take_bytes(&mut self, length: usize) -> Result<&'a [u8], EncodingError> {
        let remaining = self.input.len().saturating_sub(self.offset);
        if remaining < length {
            return Err(EncodingError::Truncated {
                needed: length,
                remaining,
            });
        }
        let start = self.offset;
        self.offset += length;
        Ok(&self.input[start..self.offset])
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RendezvousBootstrap {
    address: SocketAddr,
    server_name: CanonicalName,
    session_nonce: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RendezvousBootstrapError {
    Encoding(EncodingError),
    Name(CanonicalNameError),
    WrongMagic,
    InvalidAddressFamily(u8),
    InvalidPort,
    Ipv4MappedIpv6,
    NonZeroIpv6Scope,
    InvalidSessionNonce { actual: usize },
}

impl fmt::Display for RendezvousBootstrapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encoding(error) => error.fmt(formatter),
            Self::Name(error) => error.fmt(formatter),
            Self::WrongMagic => formatter.write_str("rendezvous bootstrap has the wrong magic"),
            Self::InvalidAddressFamily(family) => {
                write!(formatter, "unsupported rendezvous address family {family}")
            }
            Self::InvalidPort => formatter.write_str("rendezvous bootstrap port is zero"),
            Self::Ipv4MappedIpv6 => {
                formatter.write_str("IPv4-mapped IPv6 rendezvous addresses are not canonical")
            }
            Self::NonZeroIpv6Scope => formatter.write_str("rendezvous IPv6 scope id must be zero"),
            Self::InvalidSessionNonce { actual } => write!(
                formatter,
                "rendezvous session nonce has {actual} bytes; expected 32"
            ),
        }
    }
}

impl std::error::Error for RendezvousBootstrapError {}

impl From<EncodingError> for RendezvousBootstrapError {
    fn from(error: EncodingError) -> Self {
        Self::Encoding(error)
    }
}

impl From<CanonicalNameError> for RendezvousBootstrapError {
    fn from(error: CanonicalNameError) -> Self {
        Self::Name(error)
    }
}

impl RendezvousBootstrap {
    pub fn new(
        address: SocketAddr,
        server_name: impl AsRef<str>,
        session_nonce: impl AsRef<[u8]>,
    ) -> Result<Self, RendezvousBootstrapError> {
        let session_nonce = session_nonce.as_ref();
        if session_nonce.len() != 32 {
            return Err(RendezvousBootstrapError::InvalidSessionNonce {
                actual: session_nonce.len(),
            });
        }
        Self::validate_address(address)?;
        let mut nonce = [0u8; 32];
        nonce.copy_from_slice(session_nonce);
        Ok(Self {
            address,
            server_name: CanonicalName::parse(server_name.as_ref())?,
            session_nonce: nonce,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn server_name(&self) -> &CanonicalName {
        &self.server_name
    }

    pub fn session_nonce(&self) -> &[u8; 32] {
        &self.session_nonce
    }

    pub fn encode(&self) -> Result<Vec<u8>, RendezvousBootstrapError> {
        Self::validate_address(self.address)?;
        let mut encoder = Encoder::new();
        encoder.push_bytes(RENDEZVOUS_MAGIC);
        match self.address {
            SocketAddr::V4(address) => {
                encoder.push_u8(4);
                encoder.push_bytes(&address.ip().octets());
                encoder.push_u16(address.port());
            }
            SocketAddr::V6(address) => {
                encoder.push_u8(6);
                encoder.push_bytes(&address.ip().octets());
                encoder.push_u16(address.port());
            }
        }
        encoder.push_text(self.server_name.as_str())?;
        encoder.push_bytes(&self.session_nonce);
        Ok(encoder.finish())
    }

    pub fn decode(input: &[u8]) -> Result<Self, RendezvousBootstrapError> {
        let mut parser = Parser::new(input);
        if parser.read_bytes(4)? != RENDEZVOUS_MAGIC {
            return Err(RendezvousBootstrapError::WrongMagic);
        }
        let family = parser.read_u8()?;
        let address = match family {
            4 => {
                let octets: [u8; 4] = parser
                    .read_bytes(4)?
                    .try_into()
                    .expect("IPv4 address width");
                let port = parser.read_u16()?;
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(octets), port))
            }
            6 => {
                let octets: [u8; 16] = parser
                    .read_bytes(16)?
                    .try_into()
                    .expect("IPv6 address width");
                let port = parser.read_u16()?;
                SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(octets), port, 0, 0))
            }
            other => return Err(RendezvousBootstrapError::InvalidAddressFamily(other)),
        };
        if address.port() == 0 {
            return Err(RendezvousBootstrapError::InvalidPort);
        }
        let server_name = parser.read_text_with_limit(253)?;
        let server_name = CanonicalName::parse(server_name)?;
        let session_nonce = parser.read_bytes(32)?;
        let mut nonce = [0u8; 32];
        nonce.copy_from_slice(session_nonce);
        parser.finish()?;
        Self::new(address, server_name.as_str(), nonce)
    }

    pub fn sha256(&self) -> Result<[u8; 32], RendezvousBootstrapError> {
        use sha2::{Digest, Sha256};

        let digest = Sha256::digest(self.encode()?);
        let mut output = [0u8; 32];
        output.copy_from_slice(&digest);
        Ok(output)
    }

    fn validate_address(address: SocketAddr) -> Result<(), RendezvousBootstrapError> {
        if address.port() == 0 {
            return Err(RendezvousBootstrapError::InvalidPort);
        }
        match address {
            SocketAddr::V4(_) => Ok(()),
            SocketAddr::V6(address) if is_ipv4_mapped(address.ip()) => {
                Err(RendezvousBootstrapError::Ipv4MappedIpv6)
            }
            SocketAddr::V6(address) if address.scope_id() != 0 => {
                Err(RendezvousBootstrapError::NonZeroIpv6Scope)
            }
            SocketAddr::V6(_) => Ok(()),
        }
    }
}

fn is_ipv4_mapped(address: &Ipv6Addr) -> bool {
    let octets = address.octets();
    octets[..10].iter().all(|byte| *byte == 0) && octets[10] == 0xff && octets[11] == 0xff
}

impl fmt::Debug for RendezvousBootstrap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RendezvousBootstrap(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};

    use super::*;

    #[test]
    fn hex_helpers_require_lowercase_pairs() {
        assert_eq!(encode_hex(&[0x00, 0xaf]), "00af");
        assert_eq!(decode_hex("00af"), Ok(vec![0x00, 0xaf]));
        assert_eq!(decode_hex("00AF"), Err(EncodingError::InvalidHex));
        assert_eq!(decode_hex("0"), Err(EncodingError::InvalidHex));
    }

    #[test]
    fn prb2_ipv4_matches_the_contract_vector() {
        let bootstrap = RendezvousBootstrap::new(
            "127.0.0.1:4545".parse().expect("address"),
            "endpoint.test",
            [0x44; 32],
        )
        .expect("bootstrap");
        let encoded = bootstrap.encode().expect("encoding");
        assert_eq!(encoded.len(), 60);
        assert_eq!(encoded, decode_hex("50524232047f00000111c10000000d656e64706f696e742e746573744444444444444444444444444444444444444444444444444444444444444444").expect("hex"));
        assert_eq!(
            bootstrap.sha256().expect("digest"),
            decode_hex("8a19cf8867afb89ce3ead5e2560d23a6137126e1da2c44ebf669f06e238f40b3")
                .expect("hex")
                .as_slice()
        );
    }

    #[test]
    fn prb2_round_trips_ipv6_and_rejects_mapped_addresses() {
        let address: SocketAddr = "[2001:db8::1]:4545".parse().expect("IPv6 address");
        let bootstrap =
            RendezvousBootstrap::new(address, "endpoint.test", [0x44; 32]).expect("bootstrap");
        let decoded =
            RendezvousBootstrap::decode(&bootstrap.encode().expect("encoding")).expect("decoding");
        assert_eq!(decoded, bootstrap);

        let mapped = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::from([0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001]),
            4545,
            0,
            0,
        ));
        assert_eq!(
            RendezvousBootstrap::new(mapped, "endpoint.test", [0x44; 32]),
            Err(RendezvousBootstrapError::Ipv4MappedIpv6)
        );
    }

    #[test]
    fn bootstrap_debug_redacts_route_name_and_nonce() {
        let bootstrap = RendezvousBootstrap::new(
            "127.0.0.1:4545".parse().expect("address"),
            "endpoint.test",
            [0x44; 32],
        )
        .expect("bootstrap");
        let debug = format!("{bootstrap:?}");

        assert!(!debug.contains("127.0.0.1"));
        assert!(!debug.contains("endpoint.test"));
        assert!(!debug.contains("44".repeat(32).as_str()));
    }

    #[test]
    fn prb2_rejects_port_zero_trailing_truncated_and_wrong_magic() {
        let bootstrap = RendezvousBootstrap::new(
            "127.0.0.1:4545".parse().expect("address"),
            "endpoint.test",
            [0x44; 32],
        )
        .expect("bootstrap");
        let encoded = bootstrap.encode().expect("encoding");

        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(matches!(
            RendezvousBootstrap::decode(&trailing),
            Err(RendezvousBootstrapError::Encoding(
                EncodingError::TrailingBytes { .. }
            ))
        ));
        assert!(matches!(
            RendezvousBootstrap::decode(&encoded[..encoded.len() - 1]),
            Err(RendezvousBootstrapError::Encoding(
                EncodingError::Truncated { .. }
            ))
        ));

        let mut wrong_magic = encoded.clone();
        wrong_magic[0] = b'X';
        assert_eq!(
            RendezvousBootstrap::decode(&wrong_magic),
            Err(RendezvousBootstrapError::WrongMagic)
        );

        let mut port_zero = encoded;
        port_zero[9] = 0;
        port_zero[10] = 0;
        assert_eq!(
            RendezvousBootstrap::decode(&port_zero),
            Err(RendezvousBootstrapError::InvalidPort)
        );
    }
}
