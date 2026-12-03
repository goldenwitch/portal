// SPDX-License-Identifier: BUSL-1.1
//! The community manifest defined in `spec/manifest.md`.

mod constraints;
mod parse;
mod protocol;
mod render;
mod syntax;
#[cfg(test)]
pub(crate) mod tests;

use alloc::{string::String, vec::Vec};
use core::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};

use zeroize::Zeroizing;

use crate::{crypto::Sha256, encoding, extensions::Extensions};

pub use protocol::{Labeled, MacRole, PROTOCOL_BLOCK, Protocol, SignRole};

/// `L` of the community hash.
const HASH_DOMAIN: &[u8] = b"portal.community.manifest";
pub(crate) const MAX_DROPSPOTS: usize = 65_536;

/// A valid manifest in its canonical form, with the community hash of that form.
#[derive(Clone, PartialEq, Eq)]
pub struct Manifest {
    settings: ManifestSettings,
    /// Cleared when dropped: it spells out every extension's value, secret ones included.
    bytes: Zeroizing<Vec<u8>>,
    community_hash: [u8; 32],
}

impl Manifest {
    pub fn new(settings: ManifestSettings) -> Result<Self, ManifestError> {
        let violations = constraints::violations(&settings);
        if !violations.is_empty() {
            return Err(ManifestError::Constraints(violations));
        }
        let bytes = Zeroizing::new(render::render(&settings));
        let community_hash = community_hash(&Protocol::COMPOSITION.community_hash, &bytes);
        Ok(Self {
            settings,
            bytes,
            community_hash,
        })
    }

    /// Parses the canonical form.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        let manifest = Self::new(parse::parse(bytes)?)?;
        // The grammar admits only the rendering of the settings it holds, so this rejects
        // whatever else the parser let through.
        if manifest.bytes.as_slice() != bytes {
            return Err(ManifestError::Syntax {
                line: first_differing_line(&manifest.bytes, bytes),
                expected: String::from("the canonical form"),
            });
        }
        Ok(manifest)
    }

    /// Reads a `.community` file.
    pub(crate) fn from_community_file(file: &[u8]) -> Result<Self, ManifestError> {
        Self::parse(&encoding::parse_hex(file).ok_or(ManifestError::Encoding)?)
    }

    /// Reads a minted community: its `.community` file and the `.hash` file that matches it.
    pub fn from_files(community: &[u8], hash: &[u8]) -> Result<Self, ManifestError> {
        let manifest = Self::from_community_file(community)?;
        if hash != manifest.hash_file().as_bytes() {
            return Err(ManifestError::HashMismatch);
        }
        Ok(manifest)
    }

    /// The `.community` file.
    pub fn community_file(&self) -> String {
        encoding::hex(&self.bytes)
    }

    /// The `.hash` file.
    pub fn hash_file(&self) -> String {
        encoding::hex(&self.community_hash)
    }

    pub fn settings(&self) -> &ManifestSettings {
        &self.settings
    }

    /// The composition: the component that fills each role. Every manifest holds the one
    /// Protocol block, and so the one composition.
    pub fn protocol(&self) -> &Protocol {
        &Protocol::COMPOSITION
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn community_hash(&self) -> &[u8; 32] {
        &self.community_hash
    }

    /// The community's extensions (`spec/extensions.md`), which no step reads.
    pub fn extensions(&self) -> &Extensions {
        &self.settings.extensions
    }
}

/// Its settings, whose secret extension values redact themselves, and its community hash. Never
/// the canonical form, which spells out every value.
impl fmt::Debug for Manifest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Manifest")
            .field("settings", &self.settings)
            .field("community_hash", &self.hash_file())
            .finish_non_exhaustive()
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
    pub session: Session,
    /// The `[extensions]` table: not a setting, and read by no step.
    pub extensions: Extensions,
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

/// One entry of the Dropspot list.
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
    pub knock_lifetime_ms: u64,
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
    pub publication_lifetime_seconds: u64,
    pub handshake_budget_seconds: u64,
    pub idle_timeout_seconds: u64,
    pub rejoin_budget_seconds: u64,
    pub max_active_publications: u64,
}

impl Lifecycle {
    /// Lifecycle setting names in manifest order.
    pub const NAMES: [&'static str; 5] = [
        "publication_lifetime_seconds",
        "handshake_budget_seconds",
        "idle_timeout_seconds",
        "rejoin_budget_seconds",
        "max_active_publications",
    ];

    /// Each value with its name, in manifest order.
    pub fn named(&self) -> [(&'static str, u64); 5] {
        let values = [
            self.publication_lifetime_seconds,
            self.handshake_budget_seconds,
            self.idle_timeout_seconds,
            self.rejoin_budget_seconds,
            self.max_active_publications,
        ];
        core::array::from_fn(|index| (Self::NAMES[index], values[index]))
    }

    pub fn from_ordered(values: [u64; 5]) -> Self {
        let [
            publication_lifetime_seconds,
            handshake_budget_seconds,
            idle_timeout_seconds,
            rejoin_budget_seconds,
            max_active_publications,
        ] = values;
        Self {
            publication_lifetime_seconds,
            handshake_budget_seconds,
            idle_timeout_seconds,
            rejoin_budget_seconds,
            max_active_publications,
        }
    }
}

/// The `[session]` table: the bounds on a session's streams (Step 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    /// The most streams one side holds open at once.
    pub stream_limit: u64,
    /// The most streams one side opens over the session's life.
    pub stream_total: u64,
    /// The most bytes a side holds unacknowledged on one stream.
    pub stream_window_bytes: u64,
    /// The most bytes a side holds unacknowledged across all its streams.
    pub session_window_bytes: u64,
}

impl Session {
    /// Session setting names in manifest order.
    pub const NAMES: [&'static str; 4] = [
        "stream_limit",
        "stream_total",
        "stream_window_bytes",
        "session_window_bytes",
    ];

    /// Each value with its name, in manifest order.
    pub fn named(&self) -> [(&'static str, u64); 4] {
        let values = [
            self.stream_limit,
            self.stream_total,
            self.stream_window_bytes,
            self.session_window_bytes,
        ];
        core::array::from_fn(|index| (Self::NAMES[index], values[index]))
    }

    pub fn from_ordered(values: [u64; 4]) -> Self {
        let [
            stream_limit,
            stream_total,
            stream_window_bytes,
            session_window_bytes,
        ] = values;
        Self {
            stream_limit,
            stream_total,
            stream_window_bytes,
            session_window_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// A `.community` file holds something other than `Hex`.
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

/// The community hash of the canonical form, by the hash that fills the `community_hash` role.
fn community_hash(hash: &Sha256, canonical: &[u8]) -> [u8; 32] {
    hash.hash(&[
        &(HASH_DOMAIN.len() as u32).to_be_bytes(),
        HASH_DOMAIN,
        &(canonical.len() as u64).to_be_bytes(),
        canonical,
    ])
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
