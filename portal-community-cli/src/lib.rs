use std::collections::BTreeSet;

use portal::CommunityManifestIdentity;
use toml::Value;

pub const DRAFT_TEMPLATE: &str = include_str!("../examples/community.toml");

const LOCAL_BOUNDS: &[(&str, bool)] = &[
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

const FIXED_STRINGS: &[(&str, &str)] = &[
    ("protocol.round_coordinate_encoding", "u64-big-endian"),
    ("protocol.index_encoding", "u16-big-endian"),
    ("protocol.bootstrap_address_count_encoding", "u8"),
    ("protocol.bootstrap_address_family_encoding", "u8"),
    ("protocol.bootstrap_port_encoding", "u16-big-endian"),
    ("protocol.encoding.variable_length_prefix", "u32-big-endian"),
    ("protocol.encoding.fixed_integer_endianness", "big-endian"),
    (
        "protocol.encoding.signed_integer_encoding",
        "i64-twos-complement-big-endian",
    ),
    (
        "protocol.encoding.binary_header_encoding",
        "lowercase-hex-32-bytes",
    ),
    (
        "protocol.labels.discovery_context",
        "portal.discovery.context",
    ),
    (
        "protocol.labels.discovery_signature",
        "portal.discovery.signature",
    ),
    ("protocol.labels.discovery_hpke", "portal.discovery.hpke"),
    ("protocol.labels.tunnel_context", "portal.tunnel.context"),
    ("protocol.labels.tunnel_proof", "portal.tunnel.proof"),
    (
        "protocol.labels.tls_exporter",
        "EXPORTER-Portal-Authorization",
    ),
    ("protocol.pitch_crypto.hpke_mode", "base"),
    (
        "protocol.pitch_crypto.hpke_kem",
        "DHKEM(X25519, HKDF-SHA256)",
    ),
    ("protocol.pitch_crypto.hpke_kem_id", "0x0020"),
    ("protocol.pitch_crypto.hpke_kdf", "HKDF-SHA256"),
    ("protocol.pitch_crypto.hpke_kdf_id", "0x0001"),
    ("protocol.pitch_crypto.hpke_aead", "ChaCha20Poly1305"),
    ("protocol.pitch_crypto.hpke_aead_id", "0x0003"),
    ("protocol.pitch_crypto.signature", "Ed25519"),
    ("protocol.certificates.version", "X.509 v3"),
    ("protocol.certificates.identity_key", "P-256"),
    ("protocol.certificates.identity_signature", "ECDSA-SHA256"),
    ("protocol.tls.version", "1.3"),
    ("protocol.tls.alpn", "h3"),
    (
        "protocol.tunnel_authorization",
        "HMAC-SHA256 keyed by the channel secret and bound to a TLS exporter",
    ),
    ("protocol.digest_algorithm", "SHA-256"),
    (
        "protocol.negotiation_close_reason",
        "tunnel negotiation failed",
    ),
    ("protocol.opening.time_path", "/portal.Portal/Time"),
    (
        "protocol.opening.confirm_path",
        "/portal.Portal/Time/Confirm",
    ),
    ("protocol.opening.header_prefix", "portal-"),
    ("protocol.actions.header_prefix", "portal-action-"),
];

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
}

#[derive(Debug, PartialEq, Eq)]
pub struct MintSummary {
    pub community_version: String,
    pub community_hash: String,
    pub dropspot_count: usize,
    pub quorum_dropspot_count: u64,
    pub warnings: Vec<String>,
}

pub fn validate_document(document: &Value) -> ValidationReport {
    let mut report = ValidationReport::default();

    if let Err(error) = CommunityManifestIdentity::calculate(document) {
        report.errors.push(error.to_string());
    }
    match value_at(document, "manifest.community_hash") {
        Some(Value::String(hash)) if hash.is_empty() => {}
        Some(Value::String(_)) => {
            if let Err(error) = CommunityManifestIdentity::verify(document) {
                report.errors.push(error.to_string());
            }
        }
        Some(_) => report
            .errors
            .push("manifest.community_hash must be a string".to_owned()),
        None => {}
    }

    validate_dropspots(document, &mut report);
    validate_community(document, &mut report);
    validate_protocol(document, &mut report.errors);
    validate_local_bounds(document, &mut report.errors);
    validate_capacity(document, &mut report);
    validate_derived(document, &mut report);

    report
}

pub fn mint_document(document: &mut Value) -> Result<MintSummary, Vec<String>> {
    let report = validate_document(document);
    if !report.errors.is_empty() {
        return Err(report.errors);
    }

    if value_at(document, "manifest.community_hash")
        .and_then(Value::as_str)
        .is_some_and(|hash| !hash.is_empty())
    {
        return Err(vec![
            "community manifest is already minted; create a new SemVer community to change it"
                .to_owned(),
        ]);
    }

    let community_version = required_string(document, "manifest.version", &mut Vec::new())
        .expect("validation requires a community version")
        .to_owned();
    let identity =
        CommunityManifestIdentity::calculate(document).map_err(|error| vec![error.to_string()])?;
    let quorum_dropspot_count = report
        .quorum_dropspot_count
        .expect("validation derives a quorum count");
    let derived = document
        .as_table_mut()
        .expect("root TOML value is a table")
        .entry("derived")
        .or_insert_with(|| Value::Table(toml::map::Map::new()));
    let derived = derived
        .as_table_mut()
        .expect("derived TOML value is a table");
    derived.insert(
        "quorum_dropspot_count".to_owned(),
        Value::Integer(quorum_dropspot_count as i64),
    );
    let manifest = document
        .get_mut("manifest")
        .and_then(Value::as_table_mut)
        .expect("validation requires the manifest table");
    manifest.insert(
        "community_hash".to_owned(),
        Value::String(identity.hash_hex()),
    );

    Ok(MintSummary {
        community_version,
        community_hash: identity.hash_hex(),
        dropspot_count: report.dropspot_count,
        quorum_dropspot_count,
        warnings: report.warnings,
    })
}

pub fn quorum_count(numerator: u64, denominator: u64, dropspot_count: u64) -> Option<u64> {
    if numerator == 0 || denominator == 0 || numerator > denominator {
        return None;
    }
    numerator
        .checked_mul(dropspot_count)?
        .checked_add(denominator - 1)
        .map(|rounded| rounded / denominator)
}

fn validate_dropspots(document: &Value, report: &mut ValidationReport) {
    let Some(dropspots) = value_at(document, "dropspots").and_then(Value::as_array) else {
        report
            .errors
            .push("dropspots must be an ordered array of tables".to_owned());
        return;
    };
    report.dropspot_count = dropspots.len();
    if dropspots.is_empty() {
        report
            .errors
            .push("dropspots must contain at least one target".to_owned());
    }
    if dropspots.len() > usize::from(u16::MAX) + 1 {
        report
            .errors
            .push("dropspots cannot exceed the U16 index space".to_owned());
    }

    let mut names = BTreeSet::new();
    let mut storage_ids = BTreeSet::new();
    let mut fault_domains = BTreeSet::new();
    let mut all_fault_domains_present = true;
    for (index, dropspot) in dropspots.iter().enumerate() {
        let path = format!("dropspots[{index}]");
        let Some(table) = dropspot.as_table() else {
            report.errors.push(format!("{path} must be a table"));
            continue;
        };
        let name = table
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        let storage_id = table
            .get("storage_id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        let host = table
            .get("host")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        let fault_domain = table
            .get("fault_domain")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());

        if let Some(name) = name {
            if !names.insert(name.to_owned()) {
                report
                    .errors
                    .push(format!("duplicate Dropspot name `{name}`"));
            }
        } else {
            report.errors.push(format!("{path}.name is required"));
        }
        if let Some(storage_id) = storage_id {
            if !storage_ids.insert(storage_id.to_owned()) {
                report
                    .errors
                    .push(format!("duplicate storage state id `{storage_id}`"));
            }
        } else {
            report.errors.push(format!("{path}.storage_id is required"));
        }
        match host {
            Some(host) if valid_host(host) => {}
            Some(_) => report.errors.push(format!(
                "{path}.host must be a lowercase DNS name, dotted IPv4, or bracketed IPv6 literal without a port"
            )),
            None => report.errors.push(format!("{path}.host is required")),
        }
        if let Some(domain) = fault_domain {
            fault_domains.insert(domain.to_owned());
        } else {
            all_fault_domains_present = false;
        }
    }

    if !all_fault_domains_present {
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
    let slots = required_integer(document, "community.slots_per_dropspot", &mut report.errors);
    if let Some(slots) = slots {
        if slots < 2 {
            report
                .errors
                .push("community.slots_per_dropspot must be at least 2".to_owned());
        }
    }

    let slot_size = required_integer(document, "community.slot_size_bytes", &mut report.errors);
    if let Some(size) = slot_size {
        if !(4096..=65536).contains(&size) {
            report
                .errors
                .push("community.slot_size_bytes must be in 4096..=65536".to_owned());
        }
    }

    let numerator = required_integer(document, "community.quorum.numerator", &mut report.errors);
    let denominator =
        required_integer(document, "community.quorum.denominator", &mut report.errors);
    let quorum = match (numerator, denominator) {
        (Some(numerator), Some(denominator)) if numerator > 0 && denominator > 0 => {
            if numerator > denominator {
                report
                    .errors
                    .push("community.quorum must be in (0, 1]".to_owned());
                None
            } else {
                let count = quorum_count(
                    numerator as u64,
                    denominator as u64,
                    report.dropspot_count as u64,
                );
                if count.is_none() {
                    report
                        .errors
                        .push("quorum calculation overflowed".to_owned());
                }
                count
            }
        }
        (Some(_), Some(_)) => {
            report
                .errors
                .push("community.quorum numerator and denominator must be positive".to_owned());
            None
        }
        _ => None,
    };
    report.quorum_dropspot_count = quorum;

    positive_integer(
        document,
        "community.required_contiguous_rounds",
        &mut report.errors,
    );
    let round_period = positive_integer(document, "community.round_period_ms", &mut report.errors);
    let gap_limit = positive_integer(document, "community.round_gap_limit_ms", &mut report.errors);
    if let (Some(period), Some(gap)) = (round_period, gap_limit) {
        if gap <= period {
            report.errors.push(
                "community.round_gap_limit_ms must exceed community.round_period_ms".to_owned(),
            );
        }
    }
    positive_integer(
        document,
        "community.mean_poll_interval_ms",
        &mut report.errors,
    );

    let noise = value_at(document, "community.poll_schedule_noise");
    if noise.and_then(|value| value.as_table()).is_none() {
        report
            .errors
            .push("community.poll_schedule_noise must be a table".to_owned());
    }
    required_string(
        document,
        "community.poll_schedule_noise.distribution",
        &mut report.errors,
    );
    if value_at(document, "community.poll_schedule_noise.parameters")
        .and_then(Value::as_table)
        .is_none()
    {
        report
            .errors
            .push("community.poll_schedule_noise.parameters must be a table".to_owned());
    }

    let address_limit =
        positive_integer(document, "community.dial_address_limit", &mut report.errors);
    if address_limit.is_some_and(|limit| limit > 255) {
        report
            .errors
            .push("community.dial_address_limit cannot exceed 255".to_owned());
    }
    positive_integer(
        document,
        "community.request_deadline_ms",
        &mut report.errors,
    );
    let port = positive_integer(document, "community.well_known_port", &mut report.errors);
    if port.is_some_and(|port| port > 65535) {
        report
            .errors
            .push("community.well_known_port cannot exceed 65535".to_owned());
    }
    if let Some(sni) = required_string(document, "community.ip_literal_sni", &mut report.errors) {
        if !valid_dns_name(sni) {
            report
                .errors
                .push("community.ip_literal_sni must be a canonical lowercase DNS name".to_owned());
        }
    }
    validate_path(document, "community.write_path", &mut report.errors);
    validate_path(document, "community.read_path", &mut report.errors);
}

fn validate_protocol(document: &Value, errors: &mut Vec<String>) {
    for (path, expected) in FIXED_STRINGS {
        match required_string(document, path, errors) {
            Some(actual) if actual == *expected => {}
            Some(actual) => {
                errors.push(format!("{path} is fixed at `{expected}`, found `{actual}`"))
            }
            None => {}
        }
    }
    for (path, expected) in [
        ("protocol.bootstrap_nonce_bytes", 32),
        ("protocol.canonical_name_max_bytes", 253),
        ("protocol.canonical_label_max_bytes", 63),
        ("protocol.channel_text_max_bytes", 255),
        ("protocol.channel_secret_bytes", 32),
        ("protocol.clock_uncertainty_ms", 250),
        ("protocol.negotiation_close_code", 256),
        ("protocol.action_id_max_bytes", 255),
        ("protocol.certificates.tunnel_leaf_serial_random_bytes", 16),
        ("protocol.bootstrap_ipv6_scope_id", 0),
    ] {
        expect_integer(document, path, expected, errors);
    }
    for (path, expected) in [
        ("protocol.cleartext_version_marker", false),
        ("protocol.reserves_extension_space", false),
        ("protocol.reject_ipv4_mapped_ipv6", true),
        ("protocol.proof_comparison_constant_time", true),
        ("protocol.tls.mutual_certificate_authentication", true),
        ("protocol.tls.resumption_disabled", true),
        ("protocol.tls.zero_rtt_disabled", true),
    ] {
        expect_boolean(document, path, expected, errors);
    }
    expect_string_array(
        document,
        "protocol.tls.key_exchange",
        &["X25519", "secp256r1"],
        errors,
    );
    expect_string_array(
        document,
        "protocol.tls.cipher_suites",
        &["TLS_AES_128_GCM_SHA256", "TLS_CHACHA20_POLY1305_SHA256"],
        errors,
    );
    expect_integer_array(
        document,
        "protocol.bootstrap_address_families",
        &[4, 6],
        errors,
    );
    for field in [
        "threshold_sharing_scheme",
        "share_encoding",
        "correct_opening_proof",
        "share_block_encoding",
    ] {
        required_string(document, &format!("protocol.km.{field}"), errors);
    }
}

fn validate_local_bounds(document: &Value, errors: &mut Vec<String>) {
    for (setting, allows_zero) in LOCAL_BOUNDS {
        let prefix = format!("local_bounds.{setting}");
        let minimum = required_integer(document, &format!("{prefix}.minimum"), errors);
        let maximum = required_integer(document, &format!("{prefix}.maximum"), errors);
        required_bool(document, &format!("{prefix}.observable"), errors);
        if let (Some(minimum), Some(maximum)) = (minimum, maximum) {
            let lower_bound = if *allows_zero { 0 } else { 1 };
            if minimum < lower_bound {
                errors.push(format!("{prefix}.minimum must be at least {lower_bound}"));
            }
            if maximum < minimum {
                errors.push(format!("{prefix}.maximum must not be less than minimum"));
            }
        }
    }
}

fn validate_capacity(document: &Value, report: &mut ValidationReport) {
    let active_pitchers = positive_integer(
        document,
        "analysis.assumed_active_pitcher_count",
        &mut report.errors,
    );
    let slots = value_at(document, "community.slots_per_dropspot").and_then(Value::as_integer);
    let period = value_at(document, "community.round_period_ms").and_then(Value::as_integer);
    let poll = value_at(document, "community.mean_poll_interval_ms").and_then(Value::as_integer);
    let Some((active, slots, period, poll, quorum)) =
        active_pitchers.zip(slots).zip(period).zip(poll).and_then(
            |(((active, slots), period), poll)| {
                Some((active, slots, period, poll, report.quorum_dropspot_count?))
            },
        )
    else {
        return;
    };

    if slots < 2 || period <= 0 || poll <= 0 {
        return;
    }
    let expected_writes = active as f64 * poll as f64 / period as f64;
    let expected_surviving =
        report.dropspot_count as f64 * (1.0 - 1.0 / slots as f64).powf(expected_writes);
    if expected_surviving <= quorum as f64 {
        report.errors.push(format!(
            "core feasibility relation fails: expected {expected_surviving:.3} Dropspots to retain a pitch, which must exceed quorum {quorum}"
        ));
    }
}

fn validate_derived(document: &Value, report: &mut ValidationReport) {
    let has_derived_quorum = value_at(document, "derived.quorum_dropspot_count").is_some();
    if !has_derived_quorum {
        return;
    }
    let Some(quorum) = report.quorum_dropspot_count else {
        return;
    };
    match required_integer(
        document,
        "derived.quorum_dropspot_count",
        &mut report.errors,
    ) {
        Some(actual) if actual == quorum as i64 => {}
        Some(actual) => report.errors.push(format!(
            "derived.quorum_dropspot_count is {actual}, expected {quorum}"
        )),
        None => {}
    }
}

fn validate_path(document: &Value, path: &str, errors: &mut Vec<String>) {
    match required_string(document, path, errors) {
        Some(value) if value.starts_with('/') && !value.contains(['?', '#']) => {}
        Some(_) => errors.push(format!(
            "{path} must be an absolute path without a query or fragment"
        )),
        None => {}
    }
}

fn valid_host(host: &str) -> bool {
    if host.is_empty()
        || host.chars().any(char::is_whitespace)
        || host.contains("://")
        || host.contains('@')
        || host.contains('/')
        || host.contains('?')
        || host.contains('#')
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
    labels.iter().all(|label| {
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
    }) && labels
        .last()
        .is_some_and(|label| label.bytes().any(|byte| byte.is_ascii_lowercase()))
}

fn value_at<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(root, |value, component| value.as_table()?.get(component))
}

fn required_string<'a>(root: &'a Value, path: &str, errors: &mut Vec<String>) -> Option<&'a str> {
    match value_at(root, path).and_then(Value::as_str) {
        Some(value) if !value.trim().is_empty() => Some(value),
        Some(_) | None => {
            errors.push(format!("{path} is required and must be a non-empty string"));
            None
        }
    }
}

fn required_integer(root: &Value, path: &str, errors: &mut Vec<String>) -> Option<i64> {
    match value_at(root, path).and_then(Value::as_integer) {
        Some(value) => Some(value),
        None => {
            errors.push(format!("{path} is required and must be an integer"));
            None
        }
    }
}

fn required_bool(root: &Value, path: &str, errors: &mut Vec<String>) -> Option<bool> {
    match value_at(root, path).and_then(Value::as_bool) {
        Some(value) => Some(value),
        None => {
            errors.push(format!("{path} is required and must be true or false"));
            None
        }
    }
}

fn positive_integer(root: &Value, path: &str, errors: &mut Vec<String>) -> Option<i64> {
    match required_integer(root, path, errors) {
        Some(value) if value > 0 => Some(value),
        Some(_) => {
            errors.push(format!("{path} must be positive"));
            None
        }
        None => None,
    }
}

fn expect_integer(root: &Value, path: &str, expected: i64, errors: &mut Vec<String>) {
    match required_integer(root, path, errors) {
        Some(actual) if actual == expected => {}
        Some(actual) => errors.push(format!("{path} is fixed at {expected}, found {actual}")),
        None => {}
    }
}

fn expect_boolean(root: &Value, path: &str, expected: bool, errors: &mut Vec<String>) {
    match required_bool(root, path, errors) {
        Some(actual) if actual == expected => {}
        Some(actual) => errors.push(format!("{path} is fixed at {expected}, found {actual}")),
        None => {}
    }
}

fn expect_string_array(root: &Value, path: &str, expected: &[&str], errors: &mut Vec<String>) {
    let actual = value_at(root, path).and_then(Value::as_array);
    let Some(actual) = actual else {
        errors.push(format!("{path} is required and must be an array"));
        return;
    };
    let values: Option<Vec<_>> = actual.iter().map(Value::as_str).collect();
    let expected_set: BTreeSet<_> = expected.iter().copied().collect();
    if values.as_ref().is_none_or(|values| {
        values.len() != expected.len()
            || values.iter().copied().collect::<BTreeSet<_>>() != expected_set
    }) {
        errors.push(format!("{path} must be [{}]", expected.join(", ")));
    }
}

fn expect_integer_array(root: &Value, path: &str, expected: &[i64], errors: &mut Vec<String>) {
    let actual = value_at(root, path).and_then(Value::as_array);
    let Some(actual) = actual else {
        errors.push(format!("{path} is required and must be an array"));
        return;
    };
    let values: Option<Vec<_>> = actual.iter().map(Value::as_integer).collect();
    let expected_set: BTreeSet<_> = expected.iter().copied().collect();
    if values.as_ref().is_none_or(|values| {
        values.len() != expected.len()
            || values.iter().copied().collect::<BTreeSet<_>>() != expected_set
    }) {
        errors.push(format!(
            "{path} must be [{}]",
            expected
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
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
    fn template_is_parseable_and_reports_unresolved_fields() {
        let document: Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        let report = validate_document(&document);
        assert!(!report.is_valid());
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("manifest.version")));
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("local_bounds.leaf_lifetime_seconds.observable")));
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("protocol.km.threshold_sharing_scheme")));
        assert!(!report
            .errors
            .iter()
            .any(|error| error.contains("fault_domain")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("fault domains are unspecified")));
    }

    #[test]
    fn community_version_must_be_semver() {
        let mut document: Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        document["manifest"]
            .as_table_mut()
            .unwrap()
            .insert("version".to_owned(), Value::String("1".to_owned()));

        let report = validate_document(&document);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("manifest.version must be a semantic version")));
    }

    #[test]
    fn validates_lowercase_dns_and_bracketed_ipv6_targets() {
        assert!(valid_host("dropspot.example.test"));
        assert!(valid_host("127.0.0.1"));
        assert!(valid_host("[2001:db8::1]"));
        assert!(!valid_host("Dropspot.example.test"));
        assert!(!valid_host("dropspot.example.test:80"));
        assert!(!valid_host("dropspot.example.test/path"));
    }

    #[test]
    fn protocol_alternative_arrays_do_not_impose_order() {
        let mut document: Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        document["protocol"]["tls"]["key_exchange"] = Value::Array(vec![
            Value::String("secp256r1".to_owned()),
            Value::String("X25519".to_owned()),
        ]);
        document["protocol"]["tls"]["cipher_suites"] = Value::Array(vec![
            Value::String("TLS_CHACHA20_POLY1305_SHA256".to_owned()),
            Value::String("TLS_AES_128_GCM_SHA256".to_owned()),
        ]);
        document["protocol"]["bootstrap_address_families"] =
            Value::Array(vec![Value::Integer(6), Value::Integer(4)]);

        let report = validate_document(&document);
        assert!(!report
            .errors
            .iter()
            .any(|error| error.contains("protocol.tls.key_exchange")));
        assert!(!report
            .errors
            .iter()
            .any(|error| error.contains("protocol.tls.cipher_suites")));
        assert!(!report
            .errors
            .iter()
            .any(|error| error.contains("protocol.bootstrap_address_families")));
    }
}
