//! The community manifest: its validation and its verified, typed settings.

mod protocol;
mod validate;

use std::{collections::BTreeMap, fmt};

use toml::Value;

use crate::community::CommunityManifestIdentity;
use validate::value_at;

pub use validate::{validate_manifest, ValidationReport};

/// Local settings and whether their minimum bound may be zero.
const LOCAL_SETTINGS: &[(&str, bool)] = &[
    ("leaf_lifetime_seconds", false),
    ("max_peer_leaf_span_seconds", false),
    ("publication_lifetime_seconds", false),
    ("handshake_budget_seconds", false),
    ("max_connection_seconds", false),
    ("clock_skew_seconds", true),
    ("max_concurrent_handshakes", false),
    ("max_active_publications", false),
    ("max_pending_verifications", false),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidCommunityManifest(pub Vec<String>);

impl fmt::Display for InvalidCommunityManifest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.join("; "))
    }
}

impl std::error::Error for InvalidCommunityManifest {}

/// One entry of the ordered Dropspot list; its position is its index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotEntry {
    pub name: String,
    pub storage_id: String,
    pub host: String,
    pub fault_domain: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalBound {
    pub minimum: u64,
    pub maximum: u64,
    pub observable: bool,
}

/// A minted community manifest whose hash is verified and whose settings are valid.
#[derive(Debug, Clone, PartialEq)]
pub struct CommunityManifest {
    identity: CommunityManifestIdentity,
    dropspots: Vec<DropspotEntry>,
    slots_per_dropspot: u64,
    slot_size_bytes: u64,
    quorum_fraction: (u64, u64),
    quorum_dropspot_count: u64,
    required_contiguous_rounds: u64,
    round_period_ms: u64,
    round_gap_limit_ms: u64,
    mean_poll_interval_ms: u64,
    poll_schedule_noise_distribution: String,
    poll_schedule_noise_parameters: toml::Table,
    dial_address_limit: u8,
    request_deadline_ms: u64,
    well_known_port: u16,
    ip_literal_sni: String,
    write_path: String,
    read_path: String,
    local_bounds: BTreeMap<&'static str, LocalBound>,
    warnings: Vec<String>,
}

impl CommunityManifest {
    pub fn from_toml(document: &Value) -> Result<Self, InvalidCommunityManifest> {
        let report = validate_manifest(document);
        if !report.is_valid() {
            return Err(InvalidCommunityManifest(report.errors));
        }
        let identity = CommunityManifestIdentity::verify(document)
            .map_err(|error| InvalidCommunityManifest(vec![error.to_string()]))?;
        let settings = Settings(document);

        Ok(Self {
            identity,
            dropspots: settings.dropspots(),
            slots_per_dropspot: settings.unsigned("community.slots_per_dropspot"),
            slot_size_bytes: settings.unsigned("community.slot_size_bytes"),
            quorum_fraction: (
                settings.unsigned("community.quorum.numerator"),
                settings.unsigned("community.quorum.denominator"),
            ),
            quorum_dropspot_count: report
                .quorum_dropspot_count
                .expect("a valid manifest has a quorum count"),
            required_contiguous_rounds: settings.unsigned("community.required_contiguous_rounds"),
            round_period_ms: settings.unsigned("community.round_period_ms"),
            round_gap_limit_ms: settings.unsigned("community.round_gap_limit_ms"),
            mean_poll_interval_ms: settings.unsigned("community.mean_poll_interval_ms"),
            poll_schedule_noise_distribution: settings
                .string("community.poll_schedule_noise.distribution"),
            poll_schedule_noise_parameters: settings
                .table("community.poll_schedule_noise.parameters"),
            dial_address_limit: settings.narrow("community.dial_address_limit"),
            request_deadline_ms: settings.unsigned("community.request_deadline_ms"),
            well_known_port: settings.narrow("community.well_known_port"),
            ip_literal_sni: settings.string("community.ip_literal_sni"),
            write_path: settings.string("community.write_path"),
            read_path: settings.string("community.read_path"),
            local_bounds: settings.local_bounds(),
            warnings: report.warnings,
        })
    }

    pub fn identity(&self) -> &CommunityManifestIdentity {
        &self.identity
    }

    pub fn dropspots(&self) -> &[DropspotEntry] {
        &self.dropspots
    }

    /// N, the number of Dropspots.
    pub fn dropspot_count(&self) -> usize {
        self.dropspots.len()
    }

    /// M, slots per Dropspot.
    pub const fn slots_per_dropspot(&self) -> u64 {
        self.slots_per_dropspot
    }

    /// S, the slot and pitch size in bytes.
    pub const fn slot_size_bytes(&self) -> u64 {
        self.slot_size_bytes
    }

    /// q as (numerator, denominator).
    pub const fn quorum_fraction(&self) -> (u64, u64) {
        self.quorum_fraction
    }

    /// `ceil(q x N)`, computed from its inputs.
    pub const fn quorum_dropspot_count(&self) -> u64 {
        self.quorum_dropspot_count
    }

    /// P, contiguous rounds for discovery and the readiness proof.
    pub const fn required_contiguous_rounds(&self) -> u64 {
        self.required_contiguous_rounds
    }

    /// T, the round period.
    pub const fn round_period_ms(&self) -> u64 {
        self.round_period_ms
    }

    /// G, the gap limit and knock nonce lifetime.
    pub const fn round_gap_limit_ms(&self) -> u64 {
        self.round_gap_limit_ms
    }

    /// L, the mean poll interval.
    pub const fn mean_poll_interval_ms(&self) -> u64 {
        self.mean_poll_interval_ms
    }

    pub fn poll_schedule_noise_distribution(&self) -> &str {
        &self.poll_schedule_noise_distribution
    }

    pub fn poll_schedule_noise_parameters(&self) -> &toml::Table {
        &self.poll_schedule_noise_parameters
    }

    pub const fn dial_address_limit(&self) -> u8 {
        self.dial_address_limit
    }

    pub const fn request_deadline_ms(&self) -> u64 {
        self.request_deadline_ms
    }

    pub const fn well_known_port(&self) -> u16 {
        self.well_known_port
    }

    pub fn ip_literal_sni(&self) -> &str {
        &self.ip_literal_sni
    }

    pub fn write_path(&self) -> &str {
        &self.write_path
    }

    pub fn read_path(&self) -> &str {
        &self.read_path
    }

    pub fn local_bound(&self, setting: &str) -> Option<LocalBound> {
        self.local_bounds.get(setting).copied()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// Reads settings from a document that has already passed validation.
struct Settings<'a>(&'a Value);

impl Settings<'_> {
    fn value(&self, path: &str) -> &Value {
        value_at(self.0, path).unwrap_or_else(|| panic!("validated manifest has {path}"))
    }

    fn string(&self, path: &str) -> String {
        self.value(path)
            .as_str()
            .unwrap_or_else(|| panic!("validated {path} is a string"))
            .to_owned()
    }

    fn table(&self, path: &str) -> toml::Table {
        self.value(path)
            .as_table()
            .unwrap_or_else(|| panic!("validated {path} is a table"))
            .clone()
    }

    fn unsigned(&self, path: &str) -> u64 {
        self.value(path)
            .as_integer()
            .and_then(|value| u64::try_from(value).ok())
            .unwrap_or_else(|| panic!("validated {path} is a non-negative integer"))
    }

    fn narrow<T: TryFrom<u64>>(&self, path: &str) -> T {
        T::try_from(self.unsigned(path))
            .unwrap_or_else(|_| panic!("validated {path} is within its bounds"))
    }

    fn dropspots(&self) -> Vec<DropspotEntry> {
        self.value("dropspots")
            .as_array()
            .expect("validated dropspots is an array")
            .iter()
            .map(|entry| {
                let field = |name: &str| entry.get(name).and_then(Value::as_str).map(str::to_owned);
                DropspotEntry {
                    name: field("name").expect("validated Dropspot name"),
                    storage_id: field("storage_id").expect("validated Dropspot storage id"),
                    host: field("host").expect("validated Dropspot host"),
                    fault_domain: field("fault_domain").filter(|domain| !domain.trim().is_empty()),
                }
            })
            .collect()
    }

    fn local_bounds(&self) -> BTreeMap<&'static str, LocalBound> {
        LOCAL_SETTINGS
            .iter()
            .map(|(setting, _)| {
                let prefix = format!("local_bounds.{setting}");
                let bound = LocalBound {
                    minimum: self.unsigned(&format!("{prefix}.minimum")),
                    maximum: self.unsigned(&format!("{prefix}.maximum")),
                    observable: self
                        .value(&format!("{prefix}.observable"))
                        .as_bool()
                        .expect("validated observability is a boolean"),
                };
                (*setting, bound)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_incomplete_manifest_is_not_a_community_manifest() {
        let document: Value = toml::from_str(
            "[manifest]\nversion = '1.0.0'\nhash_strategy = 'sha256-portal-manifest'\ncommunity_hash = ''\n",
        )
        .unwrap();
        let error = CommunityManifest::from_toml(&document).unwrap_err();
        assert!(error
            .0
            .iter()
            .any(|error| error.contains("dropspots must be an ordered array")));
    }
}
