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

    /// Parses a manifest after removing host artifacts; see `spec/manifest.md`.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        let canonical = canonical_form(bytes);
        let manifest = Self::new(parse::parse(&canonical)?)?;
        // The grammar admits one canonical form, so rendering reproduces any accepted input.
        if manifest.bytes != canonical {
            return Err(ManifestError::Syntax {
                line: first_differing_line(&manifest.bytes, &canonical),
                expected: String::from("the canonical form"),
            });
        }
        Ok(manifest)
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

    /// N, the number of Dropspots.
    pub fn dropspot_count(&self) -> usize {
        self.settings.dropspots.len()
    }

    /// `ceil(q x N)`.
    pub fn quorum_dropspot_count(&self) -> u64 {
        let quorum = self.settings.community.quorum;
        let scaled = u128::from(quorum.numerator) * self.dropspot_count() as u128;
        let denominator = u128::from(quorum.denominator);
        u64::try_from(scaled.div_ceil(denominator)).expect("quorum count is at most N")
    }
}

/// The settings a manifest holds; [`Manifest::new`] checks them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestSettings {
    pub version: Version,
    pub dropspots: Vec<Dropspot>,
    pub community: Community,
    pub local_bounds: LocalBounds,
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
    pub name: String,
    pub storage_id: String,
    pub host: Host,
    pub fault_domain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    Dns(String),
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
            Self::Dns(name) => formatter.write_str(name),
            Self::Ipv4(address) => write!(formatter, "{address}"),
            Self::Ipv6(address) => write!(formatter, "[{address}]"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Community {
    /// M.
    pub slots_per_dropspot: u64,
    /// S.
    pub slot_size_bytes: u64,
    /// P.
    pub required_contiguous_rounds: u64,
    /// T.
    pub round_period_ms: u64,
    /// G.
    pub round_gap_limit_ms: u64,
    /// L.
    pub mean_poll_interval_ms: u64,
    pub dial_address_limit: u8,
    pub request_deadline_ms: u64,
    pub well_known_port: u16,
    pub ip_literal_sni: String,
    pub write_path: String,
    pub read_path: String,
    /// q.
    pub quorum: Quorum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quorum {
    pub numerator: u64,
    pub denominator: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    pub minimum: u64,
    pub maximum: u64,
    pub observable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalBounds {
    pub leaf_lifetime_seconds: Bound,
    pub max_peer_leaf_span_seconds: Bound,
    pub publication_lifetime_seconds: Bound,
    pub handshake_budget_seconds: Bound,
    pub max_connection_seconds: Bound,
    pub clock_skew_seconds: Bound,
    pub max_concurrent_handshakes: Bound,
    pub max_active_publications: Bound,
    pub max_pending_verifications: Bound,
}

impl LocalBounds {
    /// Local setting names in manifest order.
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

    /// Each bound with its name, in manifest order.
    pub fn named(&self) -> [(&'static str, Bound); 9] {
        let bounds = [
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
        core::array::from_fn(|index| (Self::NAMES[index], bounds[index]))
    }

    pub fn from_ordered(bounds: [Bound; 9]) -> Self {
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
        ] = bounds;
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
    /// The bytes leave the grammar at this 1-based line.
    Syntax { line: usize, expected: String },
    /// The settings break these constraints.
    Constraints(Vec<String>),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax { line, expected } => {
                write!(formatter, "line {line}: expected {expected}")
            }
            Self::Constraints(violations) => formatter.write_str(&violations.join("; ")),
        }
    }
}

/// `SHA256(U32(|L|) || L || U64(|M|) || M)` over the canonical form `M`.
fn community_hash(canonical: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update((HASH_DOMAIN.len() as u32).to_be_bytes());
    hasher.update(HASH_DOMAIN);
    hasher.update((canonical.len() as u64).to_be_bytes());
    hasher.update(canonical);
    hasher.finalize().into()
}

/// Removes host artifacts: a leading UTF-8 byte-order mark, the CR of each CR LF,
/// and a missing final LF.
fn canonical_form(bytes: &[u8]) -> Vec<u8> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut canonical = Vec::with_capacity(bytes.len() + 1);
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            continue;
        }
        canonical.push(*byte);
    }
    if canonical.last().is_some_and(|byte| *byte != b'\n') {
        canonical.push(b'\n');
    }
    canonical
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
