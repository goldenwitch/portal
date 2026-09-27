use std::collections::BTreeSet;

use toml::Value;

use super::{protocol, LOCAL_SETTINGS};
use crate::community::CommunityManifestIdentity;

/// Every problem found in a manifest, plus the values minting records.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ValidationReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub dropspot_count: usize,
    pub quorum_dropspot_count: Option<u64>,
}

impl ValidationReport {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    fn error(&mut self, message: impl Into<String>) {
        self.errors.push(message.into());
    }
}

/// Validates a draft or minted manifest; a stored community hash is verified when present.
pub fn validate_manifest(document: &Value) -> ValidationReport {
    let mut report = ValidationReport::default();
    validate_identity(document, &mut report);
    validate_dropspots(document, &mut report);
    validate_community(document, &mut report);
    validate_protocol(document, &mut report);
    validate_local_bounds(document, &mut report);
    validate_feasibility(document, &mut report);
    validate_derived(document, &mut report);
    report
}

pub(super) fn value_at<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(root, |value, key| value.as_table()?.get(key))
}

pub(super) fn quorum_count(numerator: u64, denominator: u64, dropspot_count: u64) -> Option<u64> {
    if numerator == 0 || denominator == 0 || numerator > denominator {
        return None;
    }
    numerator
        .checked_mul(dropspot_count)?
        .checked_add(denominator - 1)
        .map(|rounded| rounded / denominator)
}

fn validate_identity(document: &Value, report: &mut ValidationReport) {
    if let Err(error) = CommunityManifestIdentity::calculate(document) {
        report.error(error.to_string());
    }
    match value_at(document, "manifest.community_hash") {
        Some(Value::String(hash)) if hash.is_empty() => {}
        Some(Value::String(_)) => {
            if let Err(error) = CommunityManifestIdentity::verify(document) {
                report.error(error.to_string());
            }
        }
        Some(_) => report.error("manifest.community_hash must be a string"),
        None => {}
    }
}

fn validate_dropspots(document: &Value, report: &mut ValidationReport) {
    let Some(dropspots) = value_at(document, "dropspots").and_then(Value::as_array) else {
        report.error("dropspots must be an ordered array of tables");
        return;
    };
    report.dropspot_count = dropspots.len();
    if dropspots.is_empty() {
        report.error("dropspots must contain at least one target");
    }
    if dropspots.len() > usize::from(u16::MAX) + 1 {
        report.error("dropspots cannot exceed the U16 index space");
    }

    let mut names = BTreeSet::new();
    let mut storage_ids = BTreeSet::new();
    let mut fault_domains = BTreeSet::new();
    let mut every_fault_domain_named = true;
    for (index, dropspot) in dropspots.iter().enumerate() {
        let path = format!("dropspots[{index}]");
        if dropspot.as_table().is_none() {
            report.error(format!("{path} must be a table"));
            continue;
        }
        let field = |name| {
            dropspot
                .get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
        };

        match field("name") {
            Some(name) => {
                if !names.insert(name) {
                    report.error(format!("duplicate Dropspot name `{name}`"));
                }
            }
            None => report.error(format!("{path}.name is required")),
        }
        match field("storage_id") {
            Some(storage_id) => {
                if !storage_ids.insert(storage_id) {
                    report.error(format!("duplicate storage state id `{storage_id}`"));
                }
            }
            None => report.error(format!("{path}.storage_id is required")),
        }
        match field("host") {
            Some(host) if valid_host(host) => {}
            Some(_) => report.error(format!(
                "{path}.host must be a lowercase DNS name, dotted IPv4, or bracketed IPv6 literal without a port"
            )),
            None => report.error(format!("{path}.host is required")),
        }
        match field("fault_domain") {
            Some(domain) => {
                fault_domains.insert(domain);
            }
            None => every_fault_domain_named = false,
        }
    }

    if !every_fault_domain_named {
        report.warnings.push(
            "one or more Dropspot fault domains are unspecified; independent failure domains cannot be assessed"
                .to_owned(),
        );
    } else if !dropspots.is_empty() && fault_domains.len() < dropspots.len() {
        report.warnings.push(format!(
            "{} Dropspot indexes share fault domains; quorum counts indexes, not fault domains",
            dropspots.len() - fault_domains.len()
        ));
    }
}

fn validate_community(document: &Value, report: &mut ValidationReport) {
    if let Some(slots) = required_integer(document, "community.slots_per_dropspot", report) {
        if slots < 2 {
            report.error("community.slots_per_dropspot must be at least 2");
        }
    }
    if let Some(size) = required_integer(document, "community.slot_size_bytes", report) {
        if !(4096..=65536).contains(&size) {
            report.error("community.slot_size_bytes must be in 4096..=65536");
        }
    }
    report.quorum_dropspot_count = validate_quorum(document, report);

    positive_integer(document, "community.required_contiguous_rounds", report);
    let period = positive_integer(document, "community.round_period_ms", report);
    let gap = positive_integer(document, "community.round_gap_limit_ms", report);
    if let (Some(period), Some(gap)) = (period, gap) {
        if gap <= period {
            report.error("community.round_gap_limit_ms must exceed community.round_period_ms");
        }
    }
    positive_integer(document, "community.mean_poll_interval_ms", report);

    if value_at(document, "community.poll_schedule_noise")
        .and_then(Value::as_table)
        .is_none()
    {
        report.error("community.poll_schedule_noise must be a table");
    }
    required_string(
        document,
        "community.poll_schedule_noise.distribution",
        report,
    );
    if value_at(document, "community.poll_schedule_noise.parameters")
        .and_then(Value::as_table)
        .is_none()
    {
        report.error("community.poll_schedule_noise.parameters must be a table");
    }

    if positive_integer(document, "community.dial_address_limit", report)
        .is_some_and(|limit| limit > 255)
    {
        report.error("community.dial_address_limit cannot exceed 255");
    }
    positive_integer(document, "community.request_deadline_ms", report);
    if positive_integer(document, "community.well_known_port", report)
        .is_some_and(|port| port > 65535)
    {
        report.error("community.well_known_port cannot exceed 65535");
    }
    if let Some(sni) = required_string(document, "community.ip_literal_sni", report) {
        if !valid_dns_name(sni) {
            report.error("community.ip_literal_sni must be a canonical lowercase DNS name");
        }
    }
    for path in ["community.write_path", "community.read_path"] {
        if let Some(value) = required_string(document, path, report) {
            if !value.starts_with('/') || value.contains(['?', '#']) {
                report.error(format!(
                    "{path} must be an absolute path without a query or fragment"
                ));
            }
        }
    }
}

fn validate_quorum(document: &Value, report: &mut ValidationReport) -> Option<u64> {
    let numerator = required_integer(document, "community.quorum.numerator", report)?;
    let denominator = required_integer(document, "community.quorum.denominator", report)?;
    if numerator <= 0 || denominator <= 0 {
        report.error("community.quorum numerator and denominator must be positive");
        return None;
    }
    if numerator > denominator {
        report.error("community.quorum must be in (0, 1]");
        return None;
    }
    let count = quorum_count(
        numerator as u64,
        denominator as u64,
        report.dropspot_count as u64,
    );
    if count.is_none() {
        report.error("quorum calculation overflowed");
    }
    count
}

fn validate_protocol(document: &Value, report: &mut ValidationReport) {
    for (path, expected) in protocol::STRINGS {
        if let Some(actual) = required_string(document, path, report) {
            if actual != *expected {
                report.error(format!("{path} is fixed at `{expected}`, found `{actual}`"));
            }
        }
    }
    for (path, expected) in protocol::INTEGERS {
        if let Some(actual) = required_integer(document, path, report) {
            if actual != *expected {
                report.error(format!("{path} is fixed at {expected}, found {actual}"));
            }
        }
    }
    for (path, expected) in protocol::BOOLEANS {
        if let Some(actual) = required_bool(document, path, report) {
            if actual != *expected {
                report.error(format!("{path} is fixed at {expected}, found {actual}"));
            }
        }
    }
    for (path, expected) in protocol::STRING_SETS {
        expect_set(document, path, expected, Value::as_str, report);
    }
    for (path, expected) in protocol::INTEGER_SETS {
        expect_set(document, path, expected, Value::as_integer, report);
    }
    for path in protocol::UNDECIDED {
        required_string(document, path, report);
    }
}

fn validate_local_bounds(document: &Value, report: &mut ValidationReport) {
    for (setting, allows_zero) in LOCAL_SETTINGS {
        let prefix = format!("local_bounds.{setting}");
        let minimum = required_integer(document, &format!("{prefix}.minimum"), report);
        let maximum = required_integer(document, &format!("{prefix}.maximum"), report);
        required_bool(document, &format!("{prefix}.observable"), report);
        if let (Some(minimum), Some(maximum)) = (minimum, maximum) {
            let lowest = if *allows_zero { 0 } else { 1 };
            if minimum < lowest {
                report.error(format!("{prefix}.minimum must be at least {lowest}"));
            }
            if maximum < minimum {
                report.error(format!("{prefix}.maximum must not be less than minimum"));
            }
        }
    }
}

/// Relation 2: the expected number of Dropspots still holding a pitch exceeds the quorum.
fn validate_feasibility(document: &Value, report: &mut ValidationReport) {
    let active_pitchers =
        positive_integer(document, "analysis.assumed_active_pitcher_count", report);
    let integer = |path| value_at(document, path).and_then(Value::as_integer);
    let (Some(active_pitchers), Some(slots), Some(period), Some(poll), Some(quorum)) = (
        active_pitchers,
        integer("community.slots_per_dropspot"),
        integer("community.round_period_ms"),
        integer("community.mean_poll_interval_ms"),
        report.quorum_dropspot_count,
    ) else {
        return;
    };
    if slots < 2 || period <= 0 || poll <= 0 {
        return;
    }
    let expected_writes = active_pitchers as f64 * poll as f64 / period as f64;
    let expected_surviving =
        report.dropspot_count as f64 * (1.0 - 1.0 / slots as f64).powf(expected_writes);
    if expected_surviving <= quorum as f64 {
        report.error(format!(
            "core feasibility relation fails: expected {expected_surviving:.3} Dropspots to retain a pitch, which must exceed quorum {quorum}"
        ));
    }
}

fn validate_derived(document: &Value, report: &mut ValidationReport) {
    if value_at(document, "derived.quorum_dropspot_count").is_none() {
        return;
    }
    let Some(quorum) = report.quorum_dropspot_count else {
        return;
    };
    if let Some(recorded) = required_integer(document, "derived.quorum_dropspot_count", report) {
        if recorded != quorum as i64 {
            report.error(format!(
                "derived.quorum_dropspot_count is {recorded}, expected {quorum}"
            ));
        }
    }
}

fn valid_host(host: &str) -> bool {
    if host.is_empty()
        || host.chars().any(char::is_whitespace)
        || host.contains("://")
        || host.contains(['@', '/', '?', '#'])
        || host.ends_with('.')
        || host.chars().any(|character| character.is_ascii_uppercase())
    {
        return false;
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    if let Some(ipv6) = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    {
        return ipv6.parse::<std::net::Ipv6Addr>().is_ok();
    }
    valid_dns_name(host)
}

fn valid_dns_name(host: &str) -> bool {
    if host.is_empty()
        || host.len() > 253
        || host.ends_with('.')
        || host.chars().any(char::is_whitespace)
        || host.chars().any(|character| character.is_ascii_uppercase())
        || host.contains(':')
        || host.starts_with('[')
        || host.ends_with(']')
    {
        return false;
    }
    let labels: Vec<_> = host.split('.').collect();
    let valid_label = |label: &&str| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    labels.iter().all(valid_label)
        && labels
            .last()
            .is_some_and(|label| label.bytes().any(|byte| byte.is_ascii_lowercase()))
}

fn required_string<'a>(
    root: &'a Value,
    path: &str,
    report: &mut ValidationReport,
) -> Option<&'a str> {
    let value = value_at(root, path)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    if value.is_none() {
        report.error(format!("{path} is required and must be a non-empty string"));
    }
    value
}

fn required_integer(root: &Value, path: &str, report: &mut ValidationReport) -> Option<i64> {
    let value = value_at(root, path).and_then(Value::as_integer);
    if value.is_none() {
        report.error(format!("{path} is required and must be an integer"));
    }
    value
}

fn required_bool(root: &Value, path: &str, report: &mut ValidationReport) -> Option<bool> {
    let value = value_at(root, path).and_then(Value::as_bool);
    if value.is_none() {
        report.error(format!("{path} is required and must be true or false"));
    }
    value
}

fn positive_integer(root: &Value, path: &str, report: &mut ValidationReport) -> Option<i64> {
    let value = required_integer(root, path, report)?;
    if value <= 0 {
        report.error(format!("{path} must be positive"));
        return None;
    }
    Some(value)
}

fn expect_set<'a, T: Ord + Copy + std::fmt::Display>(
    root: &'a Value,
    path: &str,
    expected: &[T],
    element: fn(&'a Value) -> Option<T>,
    report: &mut ValidationReport,
) {
    let Some(actual) = value_at(root, path).and_then(Value::as_array) else {
        report.error(format!("{path} is required and must be an array"));
        return;
    };
    let actual: Option<Vec<T>> = actual.iter().map(element).collect();
    let expected_set: BTreeSet<T> = expected.iter().copied().collect();
    let matches = actual.is_some_and(|actual| {
        actual.len() == expected.len()
            && actual.into_iter().collect::<BTreeSet<_>>() == expected_set
    });
    if !matches {
        let listed: Vec<String> = expected.iter().map(ToString::to_string).collect();
        report.error(format!("{path} must be [{}]", listed.join(", ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quorum_count_uses_exact_ceiling() {
        assert_eq!(quorum_count(1, 4, 16), Some(4));
        assert_eq!(quorum_count(1, 3, 16), Some(6));
        assert_eq!(quorum_count(0, 4, 16), None);
        assert_eq!(quorum_count(5, 4, 16), None);
        assert_eq!(quorum_count(u64::MAX, u64::MAX, u64::MAX), None);
    }

    #[test]
    fn hosts_are_lowercase_dns_names_or_ip_literals_without_ports() {
        assert!(valid_host("dropspot.example.test"));
        assert!(valid_host("127.0.0.1"));
        assert!(valid_host("[2001:db8::1]"));
        assert!(!valid_host("Dropspot.example.test"));
        assert!(!valid_host("dropspot.example.test:80"));
        assert!(!valid_host("dropspot.example.test/path"));
    }
}
