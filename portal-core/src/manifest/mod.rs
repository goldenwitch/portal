//! The community manifest defined in `spec/manifest.md`.

mod constraints;
mod parse;
mod protocol;
mod render;
mod syntax;
#[cfg(test)]
mod tests;

use alloc::{string::String, vec::Vec};
use core::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};

use sha2::{Digest, Sha256};

pub use protocol::PROTOCOL_BLOCK;

const HASH_DOMAIN: &[u8] = b"portal.community.manifest";
pub const MAX_DROPSPOTS: usize = 65_536;

/// A valid manifest in its canonical form, with the community hash of that form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    settings: ManifestSettings,
    bytes: Vec<u8>,
    community_hash: [u8; 32],
}

impl Manifest {
    pub fn new(settings: ManifestSettings) -> Result<Self, ManifestError> {
        let violations = constraints::violations(&settings);
        if !violations.is_empty() {
            return Err(ManifestError::Constraints(violations));
        }
        let bytes = render::render(&settings);
        let community_hash = community_hash(&bytes);
        Ok(Self {
            settings,
            bytes,
            community_hash,
        })
    }

    /// Parses the canonical form; see `spec/manifest.md`.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        let manifest = Self::new(parse::parse(bytes)?)?;
        // The grammar admits one canonical form, so rendering reproduces any accepted input.
        if manifest.bytes != bytes {
            return Err(ManifestError::Syntax {
                line: first_differing_line(&manifest.bytes, bytes),
                expected: String::from("the canonical form"),
            });
        }
        Ok(manifest)
    }

    /// Reads a `.community` file: the canonical form in lowercase hexadecimal.
    pub fn from_community_file(file: &[u8]) -> Result<Self, ManifestError> {
        Self::parse(&from_hex(file).ok_or(ManifestError::Encoding)?)
    }

    /// Reads a minted community: its `.community` file and the `.hash` file that matches it.
    pub fn from_files(community: &[u8], hash: &[u8]) -> Result<Self, ManifestError> {
        let manifest = Self::from_community_file(community)?;
        if hash != manifest.hash_file().as_bytes() {
            return Err(ManifestError::HashMismatch);
        }
        Ok(manifest)
    }

    /// The `.community` file: the canonical form in lowercase hexadecimal.
    pub fn community_file(&self) -> String {
        to_hex(&self.bytes)
    }

    /// The `.hash` file: the community hash in lowercase hexadecimal.
    pub fn hash_file(&self) -> String {
        to_hex(&self.community_hash)
    }

    pub fn settings(&self) -> &ManifestSettings {
        &self.settings
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn community_hash(&self) -> &[u8; 32] {
        &self.community_hash
    }

    /// The number of Dropspots.
    pub fn dropspot_count(&self) -> usize {
        self.settings.dropspots.len()
    }

    /// `ceil(quorum x dropspot_count)`: the distinct Dropspots a window needs.
    pub fn quorum_dropspot_count(&self) -> u64 {
        quorum_count(self.settings.community.quorum, self.dropspot_count() as u64)
    }

    /// `ceil(round_quorum x window_rounds)`: the distinct rounds a window needs.
    pub fn round_quorum_count(&self) -> u64 {
        let community = &self.settings.community;
        quorum_count(community.round_quorum, community.window_rounds)
    }
}

/// The settings a manifest holds; [`Manifest::new`] checks them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestSettings {
    pub name: String,
    pub version: Version,
    pub dropspots: Vec<Dropspot>,
    pub community: Community,
    pub lifecycle: Lifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        syntax::version(text)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// One entry of the ordered Dropspot list; its position is its index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropspot {
    pub host: Host,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    Ipv4(Ipv4Addr),
    Ipv6(Ipv6Addr),
}

impl Host {
    pub fn parse(text: &str) -> Option<Self> {
        syntax::host(text)
    }
}

impl fmt::Display for Host {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ipv4(address) => write!(formatter, "{address}"),
            Self::Ipv6(address) => write!(formatter, "[{address}]"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Community {
    pub slots_per_dropspot: u64,
    pub slot_size_bytes: u64,
    pub dropspots_written_per_round: u64,
    pub dropspots_read_per_poll: u64,
    pub journal_entries: u64,
    pub opened_journal_entries: u64,
    pub window_rounds: u64,
    pub round_period_ms: u64,
    pub round_gap_limit_ms: u64,
    pub dial_address_limit: u8,
    pub request_deadline_ms: u64,
    pub well_known_port: u16,
    pub write_path: String,
    pub read_path: String,
    pub quorum: Quorum,
    pub round_quorum: Quorum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quorum {
    pub numerator: u64,
    pub denominator: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lifecycle {
    pub leaf_lifetime_seconds: u64,
    pub max_peer_leaf_span_seconds: u64,
    pub publication_lifetime_seconds: u64,
    pub handshake_budget_seconds: u64,
    pub max_connection_seconds: u64,
    pub clock_skew_seconds: u64,
    pub max_concurrent_handshakes: u64,
    pub max_active_publications: u64,
    pub max_pending_verifications: u64,
}

impl Lifecycle {
    /// Lifecycle setting names in manifest order.
    pub const NAMES: [&'static str; 9] = [
        "leaf_lifetime_seconds",
        "max_peer_leaf_span_seconds",
        "publication_lifetime_seconds",
        "handshake_budget_seconds",
        "max_connection_seconds",
        "clock_skew_seconds",
        "max_concurrent_handshakes",
        "max_active_publications",
        "max_pending_verifications",
    ];

    /// Each value with its name, in manifest order.
    pub fn named(&self) -> [(&'static str, u64); 9] {
        let values = [
            self.leaf_lifetime_seconds,
            self.max_peer_leaf_span_seconds,
            self.publication_lifetime_seconds,
            self.handshake_budget_seconds,
            self.max_connection_seconds,
            self.clock_skew_seconds,
            self.max_concurrent_handshakes,
            self.max_active_publications,
            self.max_pending_verifications,
        ];
        core::array::from_fn(|index| (Self::NAMES[index], values[index]))
    }

    pub fn from_ordered(values: [u64; 9]) -> Self {
        let [
            leaf_lifetime_seconds,
            max_peer_leaf_span_seconds,
            publication_lifetime_seconds,
            handshake_budget_seconds,
            max_connection_seconds,
            clock_skew_seconds,
            max_concurrent_handshakes,
            max_active_publications,
            max_pending_verifications,
        ] = values;
        Self {
            leaf_lifetime_seconds,
            max_peer_leaf_span_seconds,
            publication_lifetime_seconds,
            handshake_budget_seconds,
            max_connection_seconds,
            clock_skew_seconds,
            max_concurrent_handshakes,
            max_active_publications,
            max_pending_verifications,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// A `.community` file holds something other than pairs of lowercase hex digits.
    Encoding,
    /// The bytes leave the grammar at this 1-based line.
    Syntax { line: usize, expected: String },
    /// The settings break these constraints.
    Constraints(Vec<String>),
    /// A `.hash` file holds something other than the community's hash.
    HashMismatch,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encoding => {
                formatter.write_str("expected lowercase hexadecimal, two digits per byte")
            }
            Self::Syntax { line, expected } => {
                write!(formatter, "line {line}: expected {expected}")
            }
            Self::Constraints(violations) => formatter.write_str(&violations.join("; ")),
            Self::HashMismatch => {
                formatter.write_str("the .hash file must hold this community's hash")
            }
        }
    }
}

/// `ceil(numerator x total / denominator)` for `0 < numerator <= denominator`.
fn quorum_count(quorum: Quorum, total: u64) -> u64 {
    let scaled = u128::from(quorum.numerator) * u128::from(total);
    u64::try_from(scaled.div_ceil(u128::from(quorum.denominator)))
        .expect("a quorum count is at most its total")
}

/// `SHA256(U32(|L|) || L || U64(|M|) || M)` with `L` the hash domain and `M` the canonical form.
fn community_hash(canonical: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update((HASH_DOMAIN.len() as u32).to_be_bytes());
    hasher.update(HASH_DOMAIN);
    hasher.update((canonical.len() as u64).to_be_bytes());
    hasher.update(canonical);
    hasher.finalize().into()
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    hex
}

fn from_hex(hex: &[u8]) -> Option<Vec<u8>> {
    let digit = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    let (pairs, []) = hex.as_chunks::<2>() else {
        return None;
    };
    pairs
        .iter()
        .map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?))
        .collect()
}

fn first_differing_line(expected: &[u8], actual: &[u8]) -> usize {
    let offset = expected
        .iter()
        .zip(actual)
        .position(|(expected, actual)| expected != actual)
        .unwrap_or(expected.len().min(actual.len()));
    1 + actual[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
}
